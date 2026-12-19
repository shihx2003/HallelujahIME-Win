#include <windows.h>
#include <olectl.h>

#include "class_factory.hpp"
#include "guids.hpp"
#include "module_state.hpp"
#include "registration.hpp"

#include <wrl/client.h>

#include <new>

BOOL APIENTRY DllMain(HMODULE hModule, DWORD ulReasonForCall, LPVOID /*lpReserved*/) {
    switch (ulReasonForCall) {
    case DLL_PROCESS_ATTACH:
        hallelujah::tsf::g_hModule = hModule;
        ::DisableThreadLibraryCalls(hModule);
        break;
    case DLL_THREAD_ATTACH:
    case DLL_THREAD_DETACH:
        break;
    case DLL_PROCESS_DETACH:
        hallelujah::tsf::g_hModule = nullptr;
        break;
    }
    return TRUE;
}

STDAPI DllCanUnloadNow(void) {
    return hallelujah::tsf::CanDllUnload() ? S_OK : S_FALSE;
}

STDAPI DllGetClassObject(REFCLSID rclsid, REFIID riid, void** ppvObj) {
    if (ppvObj == nullptr) {
        return E_POINTER;
    }
    *ppvObj = nullptr;

    if (!IsEqualCLSID(rclsid, hallelujah::tsf::kClsidTextService)) {
        return CLASS_E_CLASSNOTAVAILABLE;
    }

    try {
        Microsoft::WRL::ComPtr<hallelujah::tsf::ClassFactory> factory;
        factory.Attach(new (std::nothrow) hallelujah::tsf::ClassFactory());
        if (!factory) {
            return E_OUTOFMEMORY;
        }
        return factory->QueryInterface(riid, ppvObj);
    } catch (...) {
        return E_FAIL;
    }
}

STDAPI DllRegisterServer(void) {
    try {
        return hallelujah::tsf::RegisterServer();
    } catch (...) {
        return E_FAIL;
    }
}

STDAPI DllUnregisterServer(void) {
    try {
        return hallelujah::tsf::UnregisterServer();
    } catch (...) {
        return E_FAIL;
    }
}
