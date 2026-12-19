#include "registration.hpp"

#include "guids.hpp"
#include "module_state.hpp"

#include <msctf.h>
#include <objbase.h>
#include <wrl/client.h>

#include <array>
#include <string>

namespace hallelujah::tsf {

namespace {

// RAII wrapper for Win32 HKEY handles.
class RegKeyHandle final {
public:
    RegKeyHandle() noexcept = default;
    explicit RegKeyHandle(HKEY key) noexcept : m_key(key) {}
    ~RegKeyHandle() noexcept {
        Reset();
    }

    RegKeyHandle(const RegKeyHandle&) = delete;
    RegKeyHandle& operator=(const RegKeyHandle&) = delete;

    HKEY Get() const noexcept { return m_key; }
    HKEY* Put() noexcept {
        Reset();
        return &m_key;
    }

    void Reset() noexcept {
        if (m_key != nullptr) {
            ::RegCloseKey(m_key);
            m_key = nullptr;
        }
    }

private:
    HKEY m_key = nullptr;
};

// RAII wrapper for COM initialization on the calling thread.
class ComInitGuard final {
public:
    ComInitGuard() noexcept {
        const HRESULT hr = ::CoInitializeEx(nullptr, COINIT_APARTMENTTHREADED);
        if (SUCCEEDED(hr)) {
            m_shouldUninit = true;
            m_hr = hr;
        } else if (hr == RPC_E_CHANGED_MODE) {
            m_shouldUninit = false;
            m_hr = S_OK;
        } else {
            m_hr = hr;
        }
    }

    ~ComInitGuard() noexcept {
        if (m_shouldUninit) {
            ::CoUninitialize();
        }
    }

    ComInitGuard(const ComInitGuard&) = delete;
    ComInitGuard& operator=(const ComInitGuard&) = delete;

    HRESULT Status() const noexcept { return m_hr; }

private:
    HRESULT m_hr = E_FAIL;
    bool m_shouldUninit = false;
};

constexpr std::array<const GUID*, 5> kTipCategories = {
    &GUID_TFCAT_TIP_KEYBOARD,
    &GUID_TFCAT_TIPCAP_IMMERSIVESUPPORT,
    &GUID_TFCAT_TIPCAP_SYSTRAYSUPPORT,
    &GUID_TFCAT_TIPCAP_UIELEMENTENABLED,
    &GUID_TFCAT_TIPCAP_COMLESS,
};

std::wstring ClsidRegistryPath() {
    std::wstring path = L"CLSID\\";
    path += kClsidTextServiceString;
    return path;
}

HRESULT RegisterComClsid(const std::wstring& modulePath) noexcept {
    try {
        const std::wstring clsidPath = ClsidRegistryPath();
        RegKeyHandle clsidKey;
        LONG status = ::RegCreateKeyExW(
            HKEY_CLASSES_ROOT,
            clsidPath.c_str(),
            0,
            nullptr,
            REG_OPTION_NON_VOLATILE,
            KEY_WRITE,
            nullptr,
            clsidKey.Put(),
            nullptr);
        if (status != ERROR_SUCCESS) {
            return HRESULT_FROM_WIN32(static_cast<DWORD>(status));
        }

        const DWORD descBytes =
            static_cast<DWORD>((std::char_traits<wchar_t>::length(kServiceDescription) + 1) * sizeof(wchar_t));
        status = ::RegSetValueExW(
            clsidKey.Get(),
            nullptr,
            0,
            REG_SZ,
            reinterpret_cast<const BYTE*>(kServiceDescription),
            descBytes);
        if (status != ERROR_SUCCESS) {
            return HRESULT_FROM_WIN32(static_cast<DWORD>(status));
        }

        RegKeyHandle inprocKey;
        status = ::RegCreateKeyExW(
            clsidKey.Get(),
            L"InprocServer32",
            0,
            nullptr,
            REG_OPTION_NON_VOLATILE,
            KEY_WRITE,
            nullptr,
            inprocKey.Put(),
            nullptr);
        if (status != ERROR_SUCCESS) {
            return HRESULT_FROM_WIN32(static_cast<DWORD>(status));
        }

        const DWORD pathBytes = static_cast<DWORD>((modulePath.size() + 1) * sizeof(wchar_t));
        status = ::RegSetValueExW(
            inprocKey.Get(),
            nullptr,
            0,
            REG_SZ,
            reinterpret_cast<const BYTE*>(modulePath.c_str()),
            pathBytes);
        if (status != ERROR_SUCCESS) {
            return HRESULT_FROM_WIN32(static_cast<DWORD>(status));
        }

        const DWORD modelBytes =
            static_cast<DWORD>((std::char_traits<wchar_t>::length(kThreadingModel) + 1) * sizeof(wchar_t));
        status = ::RegSetValueExW(
            inprocKey.Get(),
            L"ThreadingModel",
            0,
            REG_SZ,
            reinterpret_cast<const BYTE*>(kThreadingModel),
            modelBytes);
        if (status != ERROR_SUCCESS) {
            return HRESULT_FROM_WIN32(static_cast<DWORD>(status));
        }

        return S_OK;
    } catch (...) {
        return E_FAIL;
    }
}

HRESULT UnregisterComClsid() noexcept {
    try {
        const std::wstring clsidPath = ClsidRegistryPath();
        const LONG status = ::RegDeleteTreeW(HKEY_CLASSES_ROOT, clsidPath.c_str());
        if (status == ERROR_SUCCESS || status == ERROR_FILE_NOT_FOUND) {
            return S_OK;
        }
        return HRESULT_FROM_WIN32(static_cast<DWORD>(status));
    } catch (...) {
        return E_FAIL;
    }
}

HRESULT RegisterProfiles(const std::wstring& modulePath) noexcept {
    Microsoft::WRL::ComPtr<ITfInputProcessorProfileMgr> profileMgr;
    HRESULT hr = ::CoCreateInstance(
        CLSID_TF_InputProcessorProfiles,
        nullptr,
        CLSCTX_INPROC_SERVER,
        IID_PPV_ARGS(&profileMgr));
    if (FAILED(hr)) {
        return hr;
    }

    const ULONG descLen = static_cast<ULONG>(std::char_traits<wchar_t>::length(kProfileDescription));
    const ULONG iconFileLen = static_cast<ULONG>(modulePath.size());

    hr = profileMgr->RegisterProfile(
        kClsidTextService,
        kProfileLangId,
        kGuidProfile,
        kProfileDescription,
        descLen,
        modulePath.c_str(),
        iconFileLen,
        0,
        nullptr,
        0,
        TRUE,
        0);
    return hr;
}

HRESULT UnregisterProfiles() noexcept {
    Microsoft::WRL::ComPtr<ITfInputProcessorProfileMgr> profileMgr;
    HRESULT hr = ::CoCreateInstance(
        CLSID_TF_InputProcessorProfiles,
        nullptr,
        CLSCTX_INPROC_SERVER,
        IID_PPV_ARGS(&profileMgr));
    if (FAILED(hr)) {
        return hr;
    }

    hr = profileMgr->UnregisterProfile(
        kClsidTextService,
        kProfileLangId,
        kGuidProfile,
        0);
    if (hr == E_INVALIDARG || hr == HRESULT_FROM_WIN32(ERROR_FILE_NOT_FOUND)) {
        return S_OK;
    }
    return hr;
}

HRESULT RegisterCategories() noexcept {
    Microsoft::WRL::ComPtr<ITfCategoryMgr> categoryMgr;
    HRESULT hr = ::CoCreateInstance(
        CLSID_TF_CategoryMgr,
        nullptr,
        CLSCTX_INPROC_SERVER,
        IID_PPV_ARGS(&categoryMgr));
    if (FAILED(hr)) {
        return hr;
    }

    for (const GUID* category : kTipCategories) {
        hr = categoryMgr->RegisterCategory(kClsidTextService, *category, kClsidTextService);
        if (FAILED(hr)) {
            return hr;
        }
    }
    return S_OK;
}

HRESULT UnregisterCategories() noexcept {
    Microsoft::WRL::ComPtr<ITfCategoryMgr> categoryMgr;
    HRESULT hr = ::CoCreateInstance(
        CLSID_TF_CategoryMgr,
        nullptr,
        CLSCTX_INPROC_SERVER,
        IID_PPV_ARGS(&categoryMgr));
    if (FAILED(hr)) {
        return hr;
    }

    HRESULT firstFailure = S_OK;
    for (const GUID* category : kTipCategories) {
        const HRESULT stepHr =
            categoryMgr->UnregisterCategory(kClsidTextService, *category, kClsidTextService);
        if (FAILED(stepHr) && SUCCEEDED(firstFailure)) {
            firstFailure = stepHr;
        }
    }
    return firstFailure;
}

} // namespace

HRESULT RegisterServer() noexcept {
    try {
        if (g_hModule == nullptr) {
            return E_UNEXPECTED;
        }
        const std::wstring modulePath = GetModuleFilePath(g_hModule);
        if (modulePath.empty()) {
            return HRESULT_FROM_WIN32(::GetLastError());
        }

        ComInitGuard comInit;
        if (FAILED(comInit.Status())) {
            return comInit.Status();
        }

        HRESULT hr = RegisterComClsid(modulePath);
        if (FAILED(hr)) {
            return hr;
        }

        hr = RegisterProfiles(modulePath);
        if (FAILED(hr)) {
            return hr;
        }

        hr = RegisterCategories();
        if (FAILED(hr)) {
            return hr;
        }

        return S_OK;
    } catch (...) {
        return E_FAIL;
    }
}

HRESULT UnregisterServer() noexcept {
    try {
        ComInitGuard comInit;
        if (FAILED(comInit.Status())) {
            return comInit.Status();
        }

        HRESULT firstFailure = S_OK;

        const HRESULT catHr = UnregisterCategories();
        if (FAILED(catHr) && SUCCEEDED(firstFailure)) {
            firstFailure = catHr;
        }

        const HRESULT profHr = UnregisterProfiles();
        if (FAILED(profHr) && SUCCEEDED(firstFailure)) {
            firstFailure = profHr;
        }

        const HRESULT comHr = UnregisterComClsid();
        if (FAILED(comHr) && SUCCEEDED(firstFailure)) {
            firstFailure = comHr;
        }

        return firstFailure;
    } catch (...) {
        return E_FAIL;
    }
}

} // namespace hallelujah::tsf
