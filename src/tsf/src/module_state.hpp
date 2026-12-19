#pragma once

#include <windows.h>

#include <atomic>
#include <cstdint>
#include <string>

namespace hallelujah::tsf {

inline HMODULE g_hModule = nullptr;
inline std::atomic<long> g_dllRefCount{0};
inline std::atomic<std::uint32_t> g_nextSessionId{1};

inline void DllAddRef() noexcept {
    g_dllRefCount.fetch_add(1, std::memory_order_relaxed);
}

inline void DllRelease() noexcept {
    g_dllRefCount.fetch_sub(1, std::memory_order_relaxed);
}

inline bool CanDllUnload() noexcept {
    return g_dllRefCount.load(std::memory_order_acquire) == 0;
}

inline std::uint32_t AllocateSessionId() noexcept {
    return g_nextSessionId.fetch_add(1, std::memory_order_relaxed);
}

// A null module refers to the host executable, not the TSF DLL.
inline std::wstring GetModuleFilePath(HMODULE module) {
    std::wstring buffer(MAX_PATH, L'\0');
    for (;;) {
        const DWORD copied = ::GetModuleFileNameW(
            module,
            buffer.data(),
            static_cast<DWORD>(buffer.size()));
        if (copied == 0) {
            return {};
        }
        if (copied < buffer.size() - 1) {
            buffer.resize(copied);
            return buffer;
        }
        if (buffer.size() >= 32768) {
            buffer.resize(copied);
            return buffer;
        }
        buffer.resize(buffer.size() * 2);
    }
}

inline std::string GetCurrentProcessBasenameUtf8() {
    const std::wstring fullPath = GetModuleFilePath(nullptr);
    if (fullPath.empty()) {
        return "unknown";
    }

    const std::size_t sepPos = fullPath.find_last_of(L"\\/");
    const std::wstring baseName =
        (sepPos == std::wstring::npos) ? fullPath : fullPath.substr(sepPos + 1);
    if (baseName.empty()) {
        return "unknown";
    }

    const int needed = ::WideCharToMultiByte(
        CP_UTF8,
        0,
        baseName.data(),
        static_cast<int>(baseName.size()),
        nullptr,
        0,
        nullptr,
        nullptr);
    if (needed <= 0) {
        return "unknown";
    }

    std::string utf8(static_cast<std::size_t>(needed), '\0');
    const int written = ::WideCharToMultiByte(
        CP_UTF8,
        0,
        baseName.data(),
        static_cast<int>(baseName.size()),
        utf8.data(),
        needed,
        nullptr,
        nullptr);
    if (written <= 0) {
        return "unknown";
    }

    return utf8;
}

} // namespace hallelujah::tsf
