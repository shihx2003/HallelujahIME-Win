#include "text_service.hpp"

#include "edit_session.hpp"
#include "module_state.hpp"
#include "tsf_logger.hpp"

#include <new>
#include <utility>

namespace hallelujah::tsf {

namespace {

const char* EditOpName(EditOperation op) noexcept {
    switch (op) {
    case EditOperation::UpdateComposition:
        return "UpdateComposition";
    case EditOperation::CommitText:
        return "CommitText";
    case EditOperation::ClearComposition:
        return "ClearComposition";
    case EditOperation::EndCompositionKeepText:
        return "EndCompositionKeepText";
    case EditOperation::QueryCaretRect:
        return "QueryCaretRect";
    case EditOperation::AsyncQueryCaretRect:
        return "AsyncQueryCaretRect";
    }
    return "Unknown";
}

} // namespace

TextService::TextService() noexcept {
    DllAddRef();
}

TextService::~TextService() noexcept {
    DestroyClickWindow();
    m_pipeClient.Disconnect();
    DllRelease();
}

STDMETHODIMP TextService::QueryInterface(REFIID riid, void** ppvObj) noexcept {
    if (ppvObj == nullptr) {
        return E_POINTER;
    }
    *ppvObj = nullptr;

    if (IsEqualIID(riid, IID_IUnknown) ||
        IsEqualIID(riid, IID_ITfTextInputProcessor) ||
        IsEqualIID(riid, IID_ITfTextInputProcessorEx)) {
        *ppvObj = static_cast<ITfTextInputProcessorEx*>(this);
        AddRef();
        return S_OK;
    }

    if (IsEqualIID(riid, IID_ITfThreadMgrEventSink)) {
        *ppvObj = static_cast<ITfThreadMgrEventSink*>(this);
        AddRef();
        return S_OK;
    }

    if (IsEqualIID(riid, IID_ITfKeyEventSink)) {
        *ppvObj = static_cast<ITfKeyEventSink*>(this);
        AddRef();
        return S_OK;
    }

    if (IsEqualIID(riid, IID_ITfCompositionSink)) {
        *ppvObj = static_cast<ITfCompositionSink*>(this);
        AddRef();
        return S_OK;
    }

    if (IsEqualIID(riid, IID_ITfTextLayoutSink)) {
        *ppvObj = static_cast<ITfTextLayoutSink*>(this);
        AddRef();
        return S_OK;
    }

    return E_NOINTERFACE;
}

STDMETHODIMP_(ULONG) TextService::AddRef() noexcept {
    return m_refCount.fetch_add(1, std::memory_order_relaxed) + 1;
}

STDMETHODIMP_(ULONG) TextService::Release() noexcept {
    const ULONG remaining = m_refCount.fetch_sub(1, std::memory_order_acq_rel) - 1;
    if (remaining == 0) {
        delete this;
    }
    return remaining;
}

STDMETHODIMP TextService::Activate(ITfThreadMgr* ptim, TfClientId tid) noexcept {
    return ActivateEx(ptim, tid, 0);
}

STDMETHODIMP TextService::ActivateEx(ITfThreadMgr* ptim, TfClientId tid, DWORD /*dwFlags*/) noexcept {
    if (ptim == nullptr) {
        return E_INVALIDARG;
    }

    try {
        if (m_threadMgr) {
            (void)Deactivate();
        }

        m_threadMgr = ptim;
        m_clientId = tid;
        m_sessionId = AllocateSessionId();
        m_processName = GetCurrentProcessBasenameUtf8();
        m_sessionActivatedSent = false;
        SetActiveComposition(nullptr);
        m_backendComposing = false;
        m_bypassUntilBoundary = false;
        m_lastConnectFailTick = 0;

        (void)TsfLogger::Refresh(true);
        TsfLogger::Log(
            "ActivateEx session=%u proc=%s",
            m_sessionId,
            m_processName.c_str());

        HRESULT hr = AdviseThreadMgrEventSink();
        if (FAILED(hr)) {
            (void)Deactivate();
            return hr;
        }

        hr = AdviseKeyEventSink();
        if (FAILED(hr)) {
            (void)Deactivate();
            return hr;
        }

        Microsoft::WRL::ComPtr<ITfDocumentMgr> focusedDocMgr;
        if (SUCCEEDED(m_threadMgr->GetFocus(&focusedDocMgr)) && focusedDocMgr) {
            UpdateTextLayoutSinkForDocMgr(focusedDocMgr.Get());
        }

        CreateClickWindow();
        // Best-effort lazy connect; never fail activation if backend is offline.
        (void)EnsureConnected(true);
        return S_OK;
    } catch (...) {
        (void)Deactivate();
        return E_FAIL;
    }
}

STDMETHODIMP TextService::Deactivate() noexcept {
    DestroyClickWindow();
    try {
        TsfLogger::Log("Deactivate session=%u composing=%d", m_sessionId, m_isComposing ? 1 : 0);
        FinishComposition();
        m_backendComposing = false;
        if (m_pipeClient.IsConnected() && m_sessionActivatedSent) {
            protocol::PipeResponse response;
            const protocol::SessionDeactivateRequest req{m_sessionId};
            const std::int64_t startQpc = TsfLogger::QpcNow();
            if (!m_pipeClient.Transact(req, response, kIpcTimeoutMs)) {
                TsfLogger::Log(
                    "Transact SessionDeactivate FAILED session=%u elapsed_us=%lld",
                    m_sessionId,
                    static_cast<long long>(TsfLogger::ElapsedUs(startQpc)));
            }
        }
        m_pipeClient.Disconnect();
        m_sessionActivatedSent = false;
        SetActiveComposition(nullptr);

        UnadviseTextLayoutSink();
        UnadviseKeyEventSink();
        UnadviseThreadMgrEventSink();

        m_threadMgr.Reset();
        m_clientId = TF_CLIENTID_NULL;
        return S_OK;
    } catch (...) {
        m_pipeClient.Disconnect();
        SetActiveComposition(nullptr);
        UnadviseTextLayoutSink();
        m_threadMgr.Reset();
        m_clientId = TF_CLIENTID_NULL;
        return S_OK;
    }
}

HRESULT TextService::AdviseThreadMgrEventSink() noexcept {
    if (!m_threadMgr) {
        return E_UNEXPECTED;
    }

    Microsoft::WRL::ComPtr<ITfSource> source;
    HRESULT hr = m_threadMgr.As(&source);
    if (FAILED(hr) || !source) {
        return FAILED(hr) ? hr : E_NOINTERFACE;
    }

    return source->AdviseSink(
        IID_ITfThreadMgrEventSink,
        static_cast<ITfThreadMgrEventSink*>(this),
        &m_threadMgrEventSinkCookie);
}

void TextService::UnadviseThreadMgrEventSink() noexcept {
    if (!m_threadMgr || m_threadMgrEventSinkCookie == TF_INVALID_COOKIE) {
        return;
    }

    Microsoft::WRL::ComPtr<ITfSource> source;
    if (SUCCEEDED(m_threadMgr.As(&source)) && source) {
        (void)source->UnadviseSink(m_threadMgrEventSinkCookie);
    }
    m_threadMgrEventSinkCookie = TF_INVALID_COOKIE;
}

HRESULT TextService::AdviseKeyEventSink() noexcept {
    if (!m_threadMgr) {
        return E_UNEXPECTED;
    }

    Microsoft::WRL::ComPtr<ITfKeystrokeMgr> keystrokeMgr;
    HRESULT hr = m_threadMgr.As(&keystrokeMgr);
    if (FAILED(hr) || !keystrokeMgr) {
        return FAILED(hr) ? hr : E_NOINTERFACE;
    }

    return keystrokeMgr->AdviseKeyEventSink(
        m_clientId,
        static_cast<ITfKeyEventSink*>(this),
        TRUE);
}

void TextService::UnadviseKeyEventSink() noexcept {
    if (!m_threadMgr || m_clientId == TF_CLIENTID_NULL) {
        return;
    }

    Microsoft::WRL::ComPtr<ITfKeystrokeMgr> keystrokeMgr;
    if (SUCCEEDED(m_threadMgr.As(&keystrokeMgr)) && keystrokeMgr) {
        (void)keystrokeMgr->UnadviseKeyEventSink(m_clientId);
    }
}

HRESULT TextService::AdviseTextLayoutSink(ITfContext* context) noexcept {
    if (context != nullptr && context == m_layoutSinkContext.Get() &&
        m_textLayoutSinkCookie != TF_INVALID_COOKIE) {
        return S_OK;
    }

    UnadviseTextLayoutSink();

    if (context == nullptr) {
        return S_OK;
    }

    Microsoft::WRL::ComPtr<ITfSource> source;
    HRESULT hr = context->QueryInterface(IID_PPV_ARGS(&source));
    if (FAILED(hr) || !source) {
        return FAILED(hr) ? hr : E_NOINTERFACE;
    }

    DWORD cookie = TF_INVALID_COOKIE;
    hr = source->AdviseSink(
        IID_ITfTextLayoutSink,
        static_cast<ITfTextLayoutSink*>(this),
        &cookie);
    if (SUCCEEDED(hr) && cookie != TF_INVALID_COOKIE) {
        m_layoutSinkContext = context;
        m_textLayoutSinkCookie = cookie;
    }
    return hr;
}

void TextService::UnadviseTextLayoutSink() noexcept {
    if (m_layoutSinkContext && m_textLayoutSinkCookie != TF_INVALID_COOKIE) {
        Microsoft::WRL::ComPtr<ITfSource> source;
        if (SUCCEEDED(m_layoutSinkContext->QueryInterface(IID_PPV_ARGS(&source))) && source) {
            (void)source->UnadviseSink(m_textLayoutSinkCookie);
        }
    }
    m_textLayoutSinkCookie = TF_INVALID_COOKIE;
    m_layoutSinkContext.Reset();
}

void TextService::UpdateTextLayoutSinkForDocMgr(ITfDocumentMgr* docMgr) noexcept {
    if (docMgr == nullptr) {
        UnadviseTextLayoutSink();
        return;
    }

    Microsoft::WRL::ComPtr<ITfContext> topContext;
    if (SUCCEEDED(docMgr->GetTop(&topContext)) && topContext) {
        (void)AdviseTextLayoutSink(topContext.Get());
    } else {
        UnadviseTextLayoutSink();
    }
}

void TextService::NotifyFocusLostAndResetComposition() noexcept {
    const bool notify = std::exchange(m_backendComposing, false);
    FinishComposition();
    if (notify && m_pipeClient.IsConnected()) {
        protocol::PipeResponse response;
        (void)SendRequest(protocol::FocusLostRequest{m_sessionId}, response, false);
    }
}

void TextService::FinishComposition() noexcept {
    m_pendingCaretUpdate = false;
    if (!m_composition) {
        return;
    }
    // Detach before calling the host: EndComposition may synchronously re-enter
    // OnCompositionTerminated. A delayed retry must only end the captured object.
    auto owner = m_compositionContext;
    Microsoft::WRL::ComPtr<EditSession> session;
    session.Attach(new (std::nothrow) EditSession(
        this, owner.Get(), EditOperation::EndCompositionKeepText));
    SetActiveComposition(nullptr);
    if (!session || !owner || m_clientId == TF_CLIENTID_NULL) {
        return;
    }
    HRESULT result = E_FAIL;
    HRESULT request = owner->RequestEditSession(
        m_clientId, session.Get(), TF_ES_SYNC | TF_ES_READWRITE, &result);
    if (FAILED(request) || FAILED(result)) {
        request = owner->RequestEditSession(
            m_clientId, session.Get(), TF_ES_ASYNC | TF_ES_READWRITE, &result);
        TsfLogger::Log("FinishComposition retry reqHr=0x%08lX sessionHr=0x%08lX",
            static_cast<unsigned long>(request), static_cast<unsigned long>(result));
    }
}

HRESULT TextService::RequestCaretQuerySession(ITfContext* pic, bool async) noexcept {
    if (pic == nullptr || m_clientId == TF_CLIENTID_NULL) {
        return E_INVALIDARG;
    }

    try {
        const EditOperation op = async
            ? EditOperation::AsyncQueryCaretRect
            : EditOperation::QueryCaretRect;
        Microsoft::WRL::ComPtr<EditSession> session;
        session.Attach(new (std::nothrow) EditSession(
            this,
            pic,
            op,
            {},
            0,
            true));
        if (!session) {
            return E_OUTOFMEMORY;
        }

        HRESULT sessionHr = S_OK;
        const DWORD flags = async
            ? (TF_ES_ASYNCDONTCARE | TF_ES_READ)
            : (TF_ES_SYNC | TF_ES_READ);
        const HRESULT reqHr = pic->RequestEditSession(
            m_clientId,
            session.Get(),
            flags,
            &sessionHr);
        if (FAILED(reqHr) || FAILED(sessionHr)) {
            TsfLogger::Log(
                "EditSession op=%s reqHr=0x%08lX sessionHr=0x%08lX",
                EditOpName(op),
                static_cast<unsigned long>(reqHr),
                static_cast<unsigned long>(sessionHr));
        }
        if (!async && SUCCEEDED(reqHr) && SUCCEEDED(sessionHr) && !session->CaretNeedsLayoutRetry()) {
            SendCaretUpdateIfValid(session->Caret());
        }
        return SUCCEEDED(reqHr) ? sessionHr : reqHr;
    } catch (...) {
        return E_FAIL;
    }
}

STDMETHODIMP TextService::OnInitDocumentMgr(ITfDocumentMgr* /*pdim*/) noexcept {
    return S_OK;
}

STDMETHODIMP TextService::OnUninitDocumentMgr(ITfDocumentMgr* /*pdim*/) noexcept {
    return S_OK;
}

STDMETHODIMP TextService::OnSetFocus(
    ITfDocumentMgr* pdimFocus,
    ITfDocumentMgr* pdimPrevFocus) noexcept {
    if (pdimFocus != pdimPrevFocus) {
        TsfLogger::Log(
            "OnSetFocus(doc) session=%u focus=%p prev=%p composing=%d",
            m_sessionId,
            static_cast<void*>(pdimFocus),
            static_cast<void*>(pdimPrevFocus),
            m_isComposing ? 1 : 0);
        NotifyFocusLostAndResetComposition();
        UpdateTextLayoutSinkForDocMgr(pdimFocus);
    }
    return S_OK;
}

STDMETHODIMP TextService::OnPushContext(ITfContext* pic) noexcept {
    if (pic != nullptr) {
        (void)AdviseTextLayoutSink(pic);
    }
    return S_OK;
}

STDMETHODIMP TextService::OnPopContext(ITfContext* pic) noexcept {
    if (pic && pic == m_compositionContext.Get()) {
        NotifyFocusLostAndResetComposition();
    }
    if (pic != nullptr && pic == m_layoutSinkContext.Get()) {
        UnadviseTextLayoutSink();
    }
    return S_OK;
}

STDMETHODIMP TextService::OnCompositionTerminated(
    TfEditCookie /*ecWrite*/,
    ITfComposition* pComposition) noexcept {
    const bool matched = pComposition && pComposition == m_composition.Get();
    TsfLogger::Log(
        "OnCompositionTerminated session=%u matched=%d composing=%d",
        m_sessionId,
        matched ? 1 : 0,
        m_isComposing ? 1 : 0);
    if (matched) {
        SetActiveComposition(nullptr);
        NotifyFocusLostAndResetComposition();
    }
    return S_OK;
}

STDMETHODIMP TextService::OnLayoutChange(
    ITfContext* pic,
    TfLayoutCode lcode,
    ITfContextView* /*pView*/) noexcept {
    if (lcode != TF_LC_CHANGE || !m_pendingCaretUpdate || pic != m_compositionContext.Get()) {
        return S_OK;
    }
    if (pic == nullptr || m_clientId == TF_CLIENTID_NULL || !m_pipeClient.IsConnected()) {
        return S_OK;
    }

    TsfLogger::Log("OnLayoutChange session=%u retryCaret=1", m_sessionId);
    m_pendingCaretUpdate = false;
    (void)RequestCaretQuerySession(pic, true);
    return S_OK;
}

bool TextService::EnsureConnected(bool sendActivate) noexcept {
    if (m_pipeClient.IsConnected()) {
        return true;
    }

    const ULONGLONG now = ::GetTickCount64();
    if (m_lastConnectFailTick != 0 && (now - m_lastConnectFailTick) < kReconnectBackoffMs) {
        return false;
    }

    const std::int64_t connectStartQpc = TsfLogger::QpcNow();
    if (!m_pipeClient.ConnectCurrentSession(kIpcTimeoutMs)) {
        m_lastConnectFailTick = now;
        m_sessionActivatedSent = false;
        TsfLogger::Log(
            "Connect FAILED session=%u elapsed_us=%lld",
            m_sessionId,
            static_cast<long long>(TsfLogger::ElapsedUs(connectStartQpc)));
        return false;
    }

    m_lastConnectFailTick = 0;

    if (sendActivate) {
        protocol::SessionActivateRequest req{};
        req.session_id = m_sessionId;
        req.pid = ::GetCurrentProcessId();
        req.process_name = m_processName;

        protocol::PipeResponse response;
        const std::int64_t activateStartQpc = TsfLogger::QpcNow();
        if (!m_pipeClient.Transact(req, response, kIpcTimeoutMs)) {
            m_lastConnectFailTick = ::GetTickCount64();
            m_sessionActivatedSent = false;
            TsfLogger::Log(
                "Transact SessionActivate FAILED session=%u elapsed_us=%lld",
                m_sessionId,
                static_cast<long long>(TsfLogger::ElapsedUs(activateStartQpc)));
            return false;
        }
        m_sessionActivatedSent = true;
    }

    return true;
}

bool TextService::SendRequest(
    const protocol::PipeRequest& request,
    protocol::PipeResponse& outResponse,
    bool allowConnect) noexcept {
    if (!m_pipeClient.IsConnected()) {
        if (!allowConnect || !EnsureConnected(true)) {
            return false;
        }
    }

    const std::int64_t startQpc = TsfLogger::QpcNow();
    if (!m_pipeClient.Transact(request, outResponse, kIpcTimeoutMs)) {
        m_lastConnectFailTick = ::GetTickCount64();
        m_sessionActivatedSent = false;
        TsfLogger::Log(
            "Transact FAILED session=%u elapsed_us=%lld",
            m_sessionId,
            static_cast<long long>(TsfLogger::ElapsedUs(startQpc)));
        return false;
    }

    return true;
}

void TextService::SendCaretUpdateIfValid(const CaretSnapshot& caret) noexcept {
    if (!caret.valid || !m_pipeClient.IsConnected()) {
        return;
    }

    protocol::CaretUpdateRequest req{};
    req.session_id = m_sessionId;
    req.left = caret.rect.left;
    req.top = caret.rect.top;
    req.right = caret.rect.right;
    req.bottom = caret.rect.bottom;
    req.dpi = caret.dpi;
    req.hwnd = static_cast<std::uint64_t>(reinterpret_cast<std::uintptr_t>(caret.hwnd));

    protocol::PipeResponse response;
    (void)SendRequest(req, response, false);
}

std::wstring TextService::Utf8ToWide(const std::string& utf8) {
    if (utf8.empty()) {
        return {};
    }

    const int needed = ::MultiByteToWideChar(
        CP_UTF8,
        0,
        utf8.data(),
        static_cast<int>(utf8.size()),
        nullptr,
        0);
    if (needed <= 0) {
        return {};
    }

    std::wstring wide(static_cast<std::size_t>(needed), L'\0');
    const int written = ::MultiByteToWideChar(
        CP_UTF8,
        0,
        utf8.data(),
        static_cast<int>(utf8.size()),
        wide.data(),
        needed);
    if (written <= 0) {
        return {};
    }

    return wide;
}

HRESULT TextService::ApplyKeyResponse(
    ITfContext* pic,
    const protocol::KeyResponse& response,
    BOOL* pfEaten) noexcept {
    if (pfEaten == nullptr) {
        return E_POINTER;
    }

    switch (response.action) {
    case protocol::KeyAction::PassThrough:
        *pfEaten = FALSE;
        return S_OK;

    case protocol::KeyAction::ConsumedNoChange:
        *pfEaten = TRUE;
        if (pic != nullptr && (response.show_candidates || m_pendingCaretUpdate)) {
            (void)RequestCaretQuerySession(pic, false);
        }
        return S_OK;

    case protocol::KeyAction::UpdateComposition:
    case protocol::KeyAction::Commit:
    case protocol::KeyAction::Clear:
        break;
    }

    *pfEaten = FALSE;
    if (pic == nullptr || m_clientId == TF_CLIENTID_NULL ||
        (m_composition && pic != m_compositionContext.Get())) {
        return E_ABORT;
    }

    try {
        EditOperation op = EditOperation::ClearComposition;
        if (response.action == protocol::KeyAction::UpdateComposition) {
            op = EditOperation::UpdateComposition;
        } else if (response.action == protocol::KeyAction::Commit) {
            op = EditOperation::CommitText;
        }

        const bool queryCaret =
            (op == EditOperation::UpdateComposition) && response.show_candidates;
        if (op == EditOperation::CommitText || op == EditOperation::ClearComposition) {
            m_pendingCaretUpdate = false;
        }

        std::wstring wideText = (op == EditOperation::ClearComposition)
            ? std::wstring{}
            : Utf8ToWide(response.text);
        if (op != EditOperation::ClearComposition && wideText.empty()) {
            return E_INVALIDARG;
        }

        Microsoft::WRL::ComPtr<EditSession> session;
        session.Attach(new (std::nothrow) EditSession(
            this,
            pic,
            op,
            std::move(wideText),
            response.cursor_pos,
            queryCaret));
        if (!session) {
            return E_OUTOFMEMORY;
        }

        HRESULT sessionHr = S_OK;
        const HRESULT reqHr = pic->RequestEditSession(
            m_clientId,
            session.Get(),
            TF_ES_SYNC | TF_ES_READWRITE,
            &sessionHr);
        // A host may accept SetText and then reject selection or EndComposition.
        // Never replay a key whose replacement was already written.
        *pfEaten = session->TextWritten() ? TRUE : FALSE;
        const bool ok = SUCCEEDED(reqHr) && sessionHr == S_OK && session->TextWritten();
        if (!ok) {
            TsfLogger::Log(
                "EditSession FAILED op=%s reqHr=0x%08lX sessionHr=0x%08lX hasComp=%d",
                EditOpName(op),
                static_cast<unsigned long>(reqHr),
                static_cast<unsigned long>(sessionHr),
                m_composition ? 1 : 0);
            return FAILED(reqHr) ? reqHr : (FAILED(sessionHr) ? sessionHr : E_FAIL);
        }
        TsfLogger::Log(
            "EditSession op=%s reqHr=0x%08lX sessionHr=0x%08lX hasComp=%d",
            EditOpName(op),
            static_cast<unsigned long>(reqHr),
            static_cast<unsigned long>(sessionHr),
            m_composition ? 1 : 0);
        if (queryCaret && pic == m_compositionContext.Get() && !session->CaretNeedsLayoutRetry()) {
            SendCaretUpdateIfValid(session->Caret());
        }
        return S_OK;
    } catch (...) {
        return E_FAIL;
    }
}

} // namespace hallelujah::tsf
