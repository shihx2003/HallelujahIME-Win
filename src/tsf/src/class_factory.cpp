#include "class_factory.hpp"

#include "module_state.hpp"
#include "text_service.hpp"

#include <wrl/client.h>

#include <new>

namespace hallelujah::tsf {

ClassFactory::ClassFactory() noexcept {
    DllAddRef();
}

ClassFactory::~ClassFactory() noexcept {
    DllRelease();
}

STDMETHODIMP ClassFactory::QueryInterface(REFIID riid, void** ppvObj) noexcept {
    if (ppvObj == nullptr) {
        return E_POINTER;
    }
    *ppvObj = nullptr;

    if (IsEqualIID(riid, IID_IUnknown) || IsEqualIID(riid, IID_IClassFactory)) {
        *ppvObj = static_cast<IClassFactory*>(this);
        AddRef();
        return S_OK;
    }

    return E_NOINTERFACE;
}

STDMETHODIMP_(ULONG) ClassFactory::AddRef() noexcept {
    return m_refCount.fetch_add(1, std::memory_order_relaxed) + 1;
}

STDMETHODIMP_(ULONG) ClassFactory::Release() noexcept {
    const ULONG remaining = m_refCount.fetch_sub(1, std::memory_order_acq_rel) - 1;
    if (remaining == 0) {
        delete this;
    }
    return remaining;
}

STDMETHODIMP ClassFactory::CreateInstance(
    IUnknown* pUnkOuter,
    REFIID riid,
    void** ppvObj) noexcept {
    if (ppvObj == nullptr) {
        return E_POINTER;
    }
    *ppvObj = nullptr;

    if (pUnkOuter != nullptr) {
        return CLASS_E_NOAGGREGATION;
    }

    try {
        Microsoft::WRL::ComPtr<TextService> service;
        service.Attach(new (std::nothrow) TextService());
        if (!service) {
            return E_OUTOFMEMORY;
        }
        return service->QueryInterface(riid, ppvObj);
    } catch (...) {
        return E_FAIL;
    }
}

STDMETHODIMP ClassFactory::LockServer(BOOL fLock) noexcept {
    if (fLock != FALSE) {
        DllAddRef();
    } else {
        DllRelease();
    }
    return S_OK;
}

} // namespace hallelujah::tsf
