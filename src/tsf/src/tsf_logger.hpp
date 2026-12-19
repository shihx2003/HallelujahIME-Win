#pragma once

#include <windows.h>

#include <atomic>
#include <cstdarg>
#include <cstdint>
#include <cstdio>
#include <string>

#include "module_state.hpp"

namespace hallelujah::tsf {

// Strictly opt-in diagnostic logger for the TSF COM thin shell.
// Performs zero disk I/O unless `<DllDir>\data\debug_tsf.flag` exists.
// Flag presence is checked on ActivateEx and at most once every 2 seconds thereafter.
class TsfLogger final {
public:
    static std::int64_t QpcNow() noexcept {
        LARGE_INTEGER now{};
        ::QueryPerformanceCounter(&now);
        return now.QuadPart;
    }

    static std::int64_t ElapsedUs(std::int64_t startQpc) noexcept {
        static const std::int64_t kFreq = []() noexcept {
            LARGE_INTEGER freq{};
            ::QueryPerformanceFrequency(&freq);
            return freq.QuadPart;
        }();
        if (kFreq <= 0) {
            return 0;
        }
        const std::int64_t delta = QpcNow() - startQpc;
        if (delta <= 0) {
            return 0;
        }
        const std::uint64_t uDelta = static_cast<std::uint64_t>(delta);
        const std::uint64_t uFreq = static_cast<std::uint64_t>(kFreq);
        const std::uint64_t fullSec = uDelta / uFreq;
        const std::uint64_t subSec = uDelta % uFreq;
        return static_cast<std::int64_t>(fullSec * 1000000ull + (subSec * 1000000ull) / uFreq);
    }

    static bool IsEnabled() noexcept {
        const ULONGLONG nowTick = ::GetTickCount64();
        const ULONGLONG lastCheck = s_lastCheckTick.load(std::memory_order_relaxed);
        if (lastCheck == 0 || (nowTick - lastCheck) >= kFlagCheckIntervalMs) {
            return Refresh(false);
        }
        return s_enabled.load(std::memory_order_relaxed);
    }

    static bool Refresh(bool force) noexcept {
        try {
            const ULONGLONG nowTick = ::GetTickCount64();
            if (!force) {
                const ULONGLONG lastCheck = s_lastCheckTick.load(std::memory_order_relaxed);
                if (lastCheck != 0 && (nowTick - lastCheck) < kFlagCheckIntervalMs) {
                    return s_enabled.load(std::memory_order_relaxed);
                }
            }
            s_lastCheckTick.store(nowTick, std::memory_order_relaxed);

            if (g_hModule == nullptr) {
                s_enabled.store(false, std::memory_order_relaxed);
                return false;
            }

            std::wstring flagPath;
            {
                ExclusiveLock guard;
                EnsurePathsLocked();
                flagPath = s_flagPath;
            }

            if (flagPath.empty()) {
                s_enabled.store(false, std::memory_order_relaxed);
                return false;
            }

            const DWORD attrs = ::GetFileAttributesW(flagPath.c_str());
            const bool exists = (attrs != INVALID_FILE_ATTRIBUTES) &&
                                ((attrs & FILE_ATTRIBUTE_DIRECTORY) == 0);
            s_enabled.store(exists, std::memory_order_relaxed);
            return exists;
        } catch (...) {
            s_enabled.store(false, std::memory_order_relaxed);
            return false;
        }
    }

    static void Log(const char* fmt, ...) noexcept {
        if (!IsEnabled() || fmt == nullptr) {
            return;
        }

        try {
            SYSTEMTIME st{};
            ::GetLocalTime(&st);

            char body[512];
            va_list args;
            va_start(args, fmt);
            const int bodyLen = std::vsnprintf(body, sizeof(body), fmt, args);
            va_end(args);
            if (bodyLen <= 0) {
                return;
            }

            char line[640];
            const int lineLen = std::snprintf(
                line,
                sizeof(line),
                "%04u-%02u-%02u %02u:%02u:%02u.%03u [pid=%lu tid=%lu] %s\r\n",
                static_cast<unsigned>(st.wYear),
                static_cast<unsigned>(st.wMonth),
                static_cast<unsigned>(st.wDay),
                static_cast<unsigned>(st.wHour),
                static_cast<unsigned>(st.wMinute),
                static_cast<unsigned>(st.wSecond),
                static_cast<unsigned>(st.wMilliseconds),
                static_cast<unsigned long>(::GetCurrentProcessId()),
                static_cast<unsigned long>(::GetCurrentThreadId()),
                body);
            if (lineLen <= 0) {
                return;
            }

            const DWORD bytesToWrite = static_cast<DWORD>(
                (static_cast<std::size_t>(lineLen) < sizeof(line)) ? lineLen : (sizeof(line) - 1));

            bool wroteFile;
            {
                ExclusiveLock guard;
                EnsurePathsLocked();
                wroteFile = AppendToFileLocked(line, bytesToWrite);
            }

            if (!wroteFile) {
                OutputDebugFallback(line, static_cast<int>(bytesToWrite));
            }
        } catch (...) {
        }
    }

private:
    struct ExclusiveLock {
        ExclusiveLock() noexcept { AcquireSRWLockExclusive(&s_lock); }
        ~ExclusiveLock() noexcept { ReleaseSRWLockExclusive(&s_lock); }
        ExclusiveLock(const ExclusiveLock&) = delete;
        ExclusiveLock& operator=(const ExclusiveLock&) = delete;
    };
    static constexpr LONGLONG kMaxLogBytes = 8 * 1024 * 1024;
    static constexpr ULONGLONG kFlagCheckIntervalMs = 2000;

    static void EnsurePathsLocked() {
        if (s_pathsInitialized) {
            return;
        }
        const std::wstring modulePath = GetModuleFilePath(g_hModule);
        if (modulePath.empty()) {
            return;
        }
        const std::size_t sep = modulePath.find_last_of(L"\\/");
        if (sep == std::wstring::npos) {
            return;
        }
        const std::wstring dllDir = modulePath.substr(0, sep);
        s_dataDir = dllDir + L"\\data";
        s_logsDir = s_dataDir + L"\\logs";
        s_flagPath = s_dataDir + L"\\debug_tsf.flag";
        s_logPath = s_logsDir + L"\\tsf.log";
        s_pathsInitialized = true;
    }

    static bool AppendToFileLocked(const char* data, DWORD length) noexcept {
        if (s_logPath.empty()) {
            return false;
        }

        HANDLE file = ::CreateFileW(
            s_logPath.c_str(),
            FILE_APPEND_DATA | FILE_READ_ATTRIBUTES,
            FILE_SHARE_READ,
            nullptr,
            OPEN_ALWAYS,
            FILE_ATTRIBUTE_NORMAL,
            nullptr);
        if (file == INVALID_HANDLE_VALUE) {
            if (::GetLastError() == ERROR_PATH_NOT_FOUND) {
                (void)::CreateDirectoryW(s_dataDir.c_str(), nullptr);
                (void)::CreateDirectoryW(s_logsDir.c_str(), nullptr);
                file = ::CreateFileW(
                    s_logPath.c_str(),
                    FILE_APPEND_DATA | FILE_READ_ATTRIBUTES,
                    FILE_SHARE_READ,
                    nullptr,
                    OPEN_ALWAYS,
                    FILE_ATTRIBUTE_NORMAL,
                    nullptr);
            }
        }
        if (file == INVALID_HANDLE_VALUE) {
            return false;
        }

        LARGE_INTEGER size{};
        if (!::GetFileSizeEx(file, &size) || size.QuadPart > kMaxLogBytes - length) {
            ::CloseHandle(file);
            return true; // Preserve existing diagnostics without growing the file.
        }
        DWORD written = 0;
        const BOOL ok = ::WriteFile(file, data, length, &written, nullptr);
        ::CloseHandle(file);
        return ok != FALSE && written == length;
    }

    static void OutputDebugFallback(const char* utf8, int length) noexcept {
        wchar_t wide[640];
        const int converted = ::MultiByteToWideChar(
            CP_UTF8,
            0,
            utf8,
            length,
            wide,
            static_cast<int>(sizeof(wide) / sizeof(wide[0]) - 1));
        if (converted > 0) {
            wide[converted] = L'\0';
            ::OutputDebugStringW(wide);
        }
    }

    inline static SRWLOCK s_lock = SRWLOCK_INIT;
    inline static std::atomic<bool> s_enabled{false};
    inline static std::atomic<ULONGLONG> s_lastCheckTick{0};
    inline static bool s_pathsInitialized = false;
    inline static std::wstring s_dataDir;
    inline static std::wstring s_logsDir;
    inline static std::wstring s_flagPath;
    inline static std::wstring s_logPath;
};

} // namespace hallelujah::tsf
