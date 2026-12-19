#pragma once

#include <windows.h>
#include <msctf.h>
#include <wrl/client.h>

#include <atomic>
#include <cstdint>
#include <string>

#include "pipe_client.hpp"
#include "protocol.hpp"

namespace hallelujah::tsf {

struct CaretSnapshot;

// Thin Windows TSF COM text service shell.
// Delegates all input logic to the out-of-process Rust backend via Named Pipe
// with a high-resolution fail-open timeout and pure passthrough when offline.
class TextService final
    : public ITfTextInputProcessorEx,
      public ITfThreadMgrEventSink,
      public ITfKeyEventSink,
      public ITfCompositionSink,
      public ITfTextLayoutSink {
public:
    TextService() noexcept;
    ~TextService() noexcept;

    TextService(const TextService&) = delete;
    TextService& operator=(const TextService&) = delete;

    // IUnknown
    STDMETHODIMP QueryInterface(REFIID riid, void** ppvObj) noexcept override;
    STDMETHODIMP_(ULONG) AddRef() noexcept override;
    STDMETHODIMP_(ULONG) Release() noexcept override;

    // ITfTextInputProcessor
    STDMETHODIMP Activate(ITfThreadMgr* ptim, TfClientId tid) noexcept override;
    STDMETHODIMP Deactivate() noexcept override;

    // ITfTextInputProcessorEx
    STDMETHODIMP ActivateEx(ITfThreadMgr* ptim, TfClientId tid, DWORD dwFlags) noexcept override;

    // ITfThreadMgrEventSink
    STDMETHODIMP OnInitDocumentMgr(ITfDocumentMgr* pdim) noexcept override;
    STDMETHODIMP OnUninitDocumentMgr(ITfDocumentMgr* pdim) noexcept override;
    STDMETHODIMP OnSetFocus(ITfDocumentMgr* pdimFocus, ITfDocumentMgr* pdimPrevFocus) noexcept override;
    STDMETHODIMP OnPushContext(ITfContext* pic) noexcept override;
    STDMETHODIMP OnPopContext(ITfContext* pic) noexcept override;

    // ITfKeyEventSink
    STDMETHODIMP OnSetFocus(BOOL fForeground) noexcept override;
    STDMETHODIMP OnTestKeyDown(ITfContext* pic, WPARAM wParam, LPARAM lParam, BOOL* pfEaten) noexcept override;
    STDMETHODIMP OnKeyDown(ITfContext* pic, WPARAM wParam, LPARAM lParam, BOOL* pfEaten) noexcept override;
    STDMETHODIMP OnTestKeyUp(ITfContext* pic, WPARAM wParam, LPARAM lParam, BOOL* pfEaten) noexcept override;
    STDMETHODIMP OnKeyUp(ITfContext* pic, WPARAM wParam, LPARAM lParam, BOOL* pfEaten) noexcept override;
    STDMETHODIMP OnPreservedKey(ITfContext* pic, REFGUID rguid, BOOL* pfEaten) noexcept override;

    // ITfCompositionSink
    STDMETHODIMP OnCompositionTerminated(TfEditCookie ecWrite, ITfComposition* pComposition) noexcept override;

    // ITfTextLayoutSink
    STDMETHODIMP OnLayoutChange(ITfContext* pic, TfLayoutCode lcode, ITfContextView* pView) noexcept override;

    // Composition helpers used by EditSession.
    Microsoft::WRL::ComPtr<ITfComposition> ActiveComposition() const noexcept { return m_composition; }
    ITfContext* CompositionContext() const noexcept { return m_compositionContext.Get(); }
    void SetActiveComposition(ITfComposition* composition, ITfContext* owner = nullptr) noexcept {
        m_composition = composition;
        m_compositionContext = owner;
        m_isComposing = (composition != nullptr);
        if (!composition) {
            m_pendingCaretUpdate = false;
        }
    }
    bool IsComposing() const noexcept { return m_isComposing; }
    void SetPendingCaretUpdate(bool pending) noexcept { m_pendingCaretUpdate = pending; }

    // Fail-open IPC helpers.
    bool SendRequest(
        const protocol::PipeRequest& request,
        protocol::PipeResponse& outResponse,
        bool allowConnect = true) noexcept;
    void SendCaretUpdateIfValid(const CaretSnapshot& caret) noexcept;

    std::uint32_t SessionId() const noexcept { return m_sessionId; }

private:
#ifdef HALLELUJAH_TSF_TEST
    friend struct TextServiceTest;
#endif
    bool EnsureConnected(bool sendActivate) noexcept;
    void CreateClickWindow() noexcept;
    void DestroyClickWindow() noexcept;
    static LRESULT CALLBACK ClickWindowProc(HWND, UINT, WPARAM, LPARAM) noexcept;
    bool HasCompositionFocus(ITfContext* owner, ITfComposition* composition) const noexcept;
    void HandleCandidateClick(std::uint64_t revision) noexcept;
    HRESULT AdviseThreadMgrEventSink() noexcept;
    void UnadviseThreadMgrEventSink() noexcept;
    HRESULT AdviseKeyEventSink() noexcept;
    void UnadviseKeyEventSink() noexcept;
    HRESULT AdviseTextLayoutSink(ITfContext* context) noexcept;
    void UnadviseTextLayoutSink() noexcept;
    void UpdateTextLayoutSinkForDocMgr(ITfDocumentMgr* docMgr) noexcept;
    void NotifyFocusLostAndResetComposition() noexcept;
    void FinishComposition() noexcept;
    void FailOpen(UINT vk, std::uint8_t modifiers) noexcept;
    bool WantsKey(ITfContext* context, UINT vk, UINT scanCode, const BYTE keys[256],
                  std::uint8_t modifiers) noexcept;
    HRESULT RequestCaretQuerySession(ITfContext* pic, bool async) noexcept;
    HRESULT ApplyKeyResponse(
        ITfContext* pic,
        const protocol::KeyResponse& response,
        BOOL* pfEaten) noexcept;
    static std::wstring Utf8ToWide(const std::string& utf8);

    std::atomic<ULONG> m_refCount{1};
    Microsoft::WRL::ComPtr<ITfThreadMgr> m_threadMgr;
    Microsoft::WRL::ComPtr<ITfComposition> m_composition;
    Microsoft::WRL::ComPtr<ITfContext> m_compositionContext;
    Microsoft::WRL::ComPtr<ITfContext> m_layoutSinkContext;
    TfClientId m_clientId = TF_CLIENTID_NULL;
    DWORD m_threadMgrEventSinkCookie = TF_INVALID_COOKIE;
    DWORD m_textLayoutSinkCookie = TF_INVALID_COOKIE;

    protocol::PipeClient m_pipeClient;
    HWND m_clickWindow = nullptr;
    ATOM m_clickClass = 0;
    bool m_handlingClick = false;
    std::uint32_t m_sessionId = 0;
    std::string m_processName;
    bool m_sessionActivatedSent = false;
    bool m_isComposing = false;
    bool m_backendComposing = false;
    bool m_bypassUntilBoundary = false;
    bool m_pendingCaretUpdate = false;
    ULONGLONG m_lastConnectFailTick = 0;

    static constexpr std::uint32_t kIpcTimeoutMs = 80;
    static constexpr ULONGLONG kReconnectBackoffMs = 100;
};

} // namespace hallelujah::tsf
