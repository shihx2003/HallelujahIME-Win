#pragma once

#include <cstdint>
#include <string_view>

#include "protocol.hpp"

namespace hallelujah::protocol {

// Exception-free, RAII Windows Named Pipe client with strict timeout and fail-open behavior.
// Designed for use inside the injected TSF COM thin shell (no heavy allocations, no UI/TSF deps).
class PipeClient {
public:
    PipeClient() noexcept = default;
    ~PipeClient() noexcept;

    PipeClient(const PipeClient&) = delete;
    PipeClient& operator=(const PipeClient&) = delete;

    PipeClient(PipeClient&& other) noexcept;
    PipeClient& operator=(PipeClient&& other) noexcept;

    // Connect to an explicit pipe name within timeoutMs. Returns false on error/timeout.
    bool Connect(std::wstring_view pipeName, uint32_t timeoutMs = kDefaultTimeoutMs) noexcept;

    // Convenience helper connecting to `\\.\pipe\HallelujahIME-Win-<CurrentSessionId>`.
    bool ConnectCurrentSession(uint32_t timeoutMs = kDefaultTimeoutMs) noexcept;

    // Encode request, write frame, read response frame, and decode within timeoutMs total.
    // On any failure or timeout, disconnects (fail-open) and returns false.
    bool Transact(
        const PipeRequest& request,
        PipeResponse& outResponse,
        uint32_t timeoutMs = kDefaultTimeoutMs) noexcept;

    // Close the underlying pipe handle if open.
    void Disconnect() noexcept;

    // Returns true when a pipe handle is currently open.
    bool IsConnected() const noexcept;

private:
    // Opaque HANDLE storage avoids pulling <Windows.h> into consumer headers.
    void* m_handle = nullptr;
};

}  // namespace hallelujah::protocol
