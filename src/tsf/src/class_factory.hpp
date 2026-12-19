#pragma once

#include <windows.h>
#include <unknwn.h>

#include <atomic>

namespace hallelujah::tsf {

class ClassFactory final : public IClassFactory {
public:
    ClassFactory() noexcept;
    ~ClassFactory() noexcept;

    ClassFactory(const ClassFactory&) = delete;
    ClassFactory& operator=(const ClassFactory&) = delete;

    // IUnknown
    STDMETHODIMP QueryInterface(REFIID riid, void** ppvObj) noexcept override;
    STDMETHODIMP_(ULONG) AddRef() noexcept override;
    STDMETHODIMP_(ULONG) Release() noexcept override;

    // IClassFactory
    STDMETHODIMP CreateInstance(IUnknown* pUnkOuter, REFIID riid, void** ppvObj) noexcept override;
    STDMETHODIMP LockServer(BOOL fLock) noexcept override;

private:
    std::atomic<ULONG> m_refCount{1};
};

} // namespace hallelujah::tsf
