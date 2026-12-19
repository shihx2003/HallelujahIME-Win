#include "pipe_client.hpp"

#ifndef WIN32_LEAN_AND_MEAN
#define WIN32_LEAN_AND_MEAN
#endif
#ifndef NOMINMAX
#define NOMINMAX
#endif
#include <Windows.h>

#include <limits>
#include <string>
#include <vector>

namespace hallelujah::protocol {
namespace {

class ScopedHandle {
public:
    explicit ScopedHandle(HANDLE h = nullptr) noexcept : m_handle(h) {}
    ~ScopedHandle() noexcept { Reset(); }

    ScopedHandle(const ScopedHandle&) = delete;
    ScopedHandle& operator=(const ScopedHandle&) = delete;

    HANDLE Get() const noexcept { return m_handle; }
    bool IsValid() const noexcept { return m_handle != nullptr && m_handle != INVALID_HANDLE_VALUE; }

    void Reset(HANDLE next = nullptr) noexcept {
        if (IsValid()) {
            ::CloseHandle(m_handle);
        }
        m_handle = next;
    }

private:
    HANDLE m_handle = nullptr;
};

int64_t QpcFrequency() noexcept {
    static const int64_t kFreq = []() noexcept {
        LARGE_INTEGER freq{};
        ::QueryPerformanceFrequency(&freq);
        return freq.QuadPart;
    }();
    return kFreq;
}

int64_t QpcNow() noexcept {
    LARGE_INTEGER now{};
    ::QueryPerformanceCounter(&now);
    return now.QuadPart;
}

int64_t MakeDeadlineQpc(uint32_t timeoutMs) noexcept {
    const int64_t freq = QpcFrequency();
    const int64_t now = QpcNow();
    if (freq <= 0 || timeoutMs == 0) {
        return now;
    }
    const int64_t ticks =
        (freq / 1000) * static_cast<int64_t>(timeoutMs) +
        ((freq % 1000) * static_cast<int64_t>(timeoutMs)) / 1000;
    return now + ticks;
}

DWORD RemainingMs(int64_t deadlineQpc) noexcept {
    const int64_t freq = QpcFrequency();
    if (freq <= 0) {
        return 0;
    }
    const int64_t now = QpcNow();
    if (now >= deadlineQpc) {
        return 0;
    }
    const uint64_t uRem = static_cast<uint64_t>(deadlineQpc - now);
    const uint64_t uFreq = static_cast<uint64_t>(freq);
    const uint64_t fullSec = uRem / uFreq;
    const uint64_t subSec = uRem % uFreq;
    // Ceiling round sub-millisecond remainder to at least 1ms to avoid premature false timeouts.
    const uint64_t subMs = (subSec * 1000ull + uFreq - 1ull) / uFreq;
    const uint64_t remMs = fullSec * 1000ull + subMs;
    constexpr uint64_t kMaxWait = static_cast<uint64_t>(INFINITE - 1);
    return static_cast<DWORD>(remMs > kMaxWait ? kMaxWait : (remMs == 0 ? 1 : remMs));
}

bool WaitOverlapped(HANDLE pipe, OVERLAPPED& overlapped, DWORD timeoutMs, DWORD& outBytes) noexcept {
    const DWORD waitRes = ::WaitForSingleObject(overlapped.hEvent, timeoutMs);
    if (waitRes == WAIT_OBJECT_0) {
        return ::GetOverlappedResult(pipe, &overlapped, &outBytes, FALSE) != FALSE;
    }
    // Cancel pending I/O and wait until the kernel finishes touching stack OVERLAPPED/buffer.
    ::CancelIoEx(pipe, &overlapped);
    return ::GetOverlappedResult(pipe, &overlapped, &outBytes, TRUE) != FALSE;
}

bool WriteAllOverlapped(
    HANDLE pipe,
    const uint8_t* data,
    size_t length,
    int64_t deadlineQpc) noexcept {
    ScopedHandle event(::CreateEventW(nullptr, TRUE, FALSE, nullptr));
    if (!event.IsValid()) {
        return false;
    }

    size_t offset = 0;
    while (offset < length) {
        const DWORD waitMs = RemainingMs(deadlineQpc);
        if (waitMs == 0) {
            return false;
        }
        ::ResetEvent(event.Get());
        OVERLAPPED overlapped{};
        overlapped.hEvent = event.Get();

        const size_t remaining = length - offset;
        const DWORD chunk = static_cast<DWORD>(
            remaining > static_cast<size_t>(std::numeric_limits<DWORD>::max())
                ? std::numeric_limits<DWORD>::max()
                : remaining);
        DWORD written = 0;
        const BOOL ok = ::WriteFile(pipe, data + offset, chunk, &written, &overlapped);
        if (!ok) {
            if (::GetLastError() != ERROR_IO_PENDING) {
                return false;
            }
            if (!WaitOverlapped(pipe, overlapped, waitMs, written)) {
                return false;
            }
        }
        if (written == 0) {
            return false;
        }
        offset += written;
    }
    return true;
}

bool ReadExactOverlapped(
    HANDLE pipe,
    uint8_t* data,
    size_t length,
    int64_t deadlineQpc) noexcept {
    ScopedHandle event(::CreateEventW(nullptr, TRUE, FALSE, nullptr));
    if (!event.IsValid()) {
        return false;
    }

    size_t offset = 0;
    while (offset < length) {
        const DWORD waitMs = RemainingMs(deadlineQpc);
        if (waitMs == 0) {
            return false;
        }
        ::ResetEvent(event.Get());
        OVERLAPPED overlapped{};
        overlapped.hEvent = event.Get();

        const size_t remaining = length - offset;
        const DWORD chunk = static_cast<DWORD>(
            remaining > static_cast<size_t>(std::numeric_limits<DWORD>::max())
                ? std::numeric_limits<DWORD>::max()
                : remaining);
        DWORD bytesRead = 0;
        const BOOL ok = ::ReadFile(pipe, data + offset, chunk, &bytesRead, &overlapped);
        if (!ok) {
            if (::GetLastError() != ERROR_IO_PENDING) {
                return false;
            }
            if (!WaitOverlapped(pipe, overlapped, waitMs, bytesRead)) {
                return false;
            }
        }
        if (bytesRead == 0) {
            return false;
        }
        offset += bytesRead;
    }
    return true;
}

}  // namespace

PipeClient::~PipeClient() noexcept {
    Disconnect();
}

PipeClient::PipeClient(PipeClient&& other) noexcept : m_handle(other.m_handle) {
    other.m_handle = nullptr;
}

PipeClient& PipeClient::operator=(PipeClient&& other) noexcept {
    if (this != &other) {
        Disconnect();
        m_handle = other.m_handle;
        other.m_handle = nullptr;
    }
    return *this;
}

bool PipeClient::Connect(std::wstring_view pipeName, uint32_t timeoutMs) noexcept {
    try {
        Disconnect();
        if (pipeName.empty()) {
            return false;
        }
        std::wstring nullTerminated(pipeName);
        const int64_t deadline = MakeDeadlineQpc(timeoutMs);

        for (;;) {
            HANDLE raw = ::CreateFileW(
                nullTerminated.c_str(),
                GENERIC_READ | GENERIC_WRITE,
                0,
                nullptr,
                OPEN_EXISTING,
                FILE_FLAG_OVERLAPPED,
                nullptr);
            if (raw != INVALID_HANDLE_VALUE && raw != nullptr) {
                m_handle = raw;
                return true;
            }

            const DWORD err = ::GetLastError();
            if (err != ERROR_PIPE_BUSY) {
                return false;
            }

            const DWORD waitMs = RemainingMs(deadline);
            if (waitMs == 0) {
                return false;
            }
            if (!::WaitNamedPipeW(nullTerminated.c_str(), waitMs)) {
                return false;
            }
        }
    } catch (...) {
        Disconnect();
        return false;
    }
}

bool PipeClient::ConnectCurrentSession(uint32_t timeoutMs) noexcept {
    try {
        const std::wstring name = PipeNameForCurrentSession();
        if (name.empty()) {
            return false;
        }
        return Connect(name, timeoutMs);
    } catch (...) {
        return false;
    }
}

bool PipeClient::Transact(
    const PipeRequest& request,
    PipeResponse& outResponse,
    uint32_t timeoutMs) noexcept {
    try {
        if (!IsConnected()) {
            return false;
        }
        HANDLE pipe = static_cast<HANDLE>(m_handle);
        const int64_t deadline = MakeDeadlineQpc(timeoutMs);

        std::vector<uint8_t> reqFrame;
        if (!EncodeRequest(request, reqFrame)) {
            return false;
        }
        if (!WriteAllOverlapped(pipe, reqFrame.data(), reqFrame.size(), deadline)) {
            Disconnect();
            return false;
        }

        uint8_t header[kFrameHeaderSize]{};
        if (!ReadExactOverlapped(pipe, header, kFrameHeaderSize, deadline)) {
            Disconnect();
            return false;
        }

        uint32_t payloadLen = 0;
        uint8_t version = 0;
        uint8_t msgType = 0;
        if (!DecodeHeader(header, payloadLen, version, msgType)) {
            Disconnect();
            return false;
        }

        std::vector<uint8_t> respFrame(kFrameHeaderSize + payloadLen);
        for (size_t i = 0; i < kFrameHeaderSize; ++i) {
            respFrame[i] = header[i];
        }
        if (payloadLen > 0) {
            if (!ReadExactOverlapped(pipe, respFrame.data() + kFrameHeaderSize, payloadLen, deadline)) {
                Disconnect();
                return false;
            }
        }

        auto decoded = DecodeResponse(respFrame);
        if (!decoded.has_value()) {
            Disconnect();
            return false;
        }
        const auto* ping = std::get_if<PingRequest>(&request);
        const auto* pong = std::get_if<PongResponse>(&*decoded);
        const bool expected = ping ? (pong && pong->seq == ping->seq)
            : (std::holds_alternative<KeyEventRequest>(request) ||
               std::holds_alternative<TakeClickRequest>(request))
                ? std::holds_alternative<KeyResponse>(*decoded)
                : std::holds_alternative<AckResponse>(*decoded);
        if (!expected) {
            Disconnect();
            return false;
        }
        outResponse = std::move(*decoded);
        return true;
    } catch (...) {
        Disconnect();
        return false;
    }
}

void PipeClient::Disconnect() noexcept {
    if (m_handle != nullptr && m_handle != INVALID_HANDLE_VALUE) {
        ::CloseHandle(static_cast<HANDLE>(m_handle));
    }
    m_handle = nullptr;
}

bool PipeClient::IsConnected() const noexcept {
    return m_handle != nullptr && m_handle != INVALID_HANDLE_VALUE;
}

}  // namespace hallelujah::protocol
