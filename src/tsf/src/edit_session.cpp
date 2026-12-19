#include "edit_session.hpp"

#include "module_state.hpp"
#include "text_service.hpp"

#include <algorithm>
#include <limits>

namespace hallelujah::tsf {

namespace {

bool IsRectValid(const RECT& rc) noexcept {
    return (rc.right > rc.left) || (rc.bottom > rc.top);
}

CaretSnapshot FallbackGuiThreadCaret(HWND preferredHwnd) noexcept {
    CaretSnapshot snapshot{};
    GUITHREADINFO info{};
    info.cbSize = sizeof(info);
    if (::GetGUIThreadInfo(0, &info) == FALSE) {
        snapshot.hwnd = preferredHwnd;
        if (preferredHwnd != nullptr) {
            const UINT dpi = ::GetDpiForWindow(preferredHwnd);
            snapshot.dpi = (dpi > 0) ? dpi : USER_DEFAULT_SCREEN_DPI;
        }
        return snapshot;
    }

    HWND caretHwnd = (info.hwndCaret != nullptr) ? info.hwndCaret : info.hwndFocus;
    if (caretHwnd == nullptr) {
        caretHwnd = preferredHwnd;
    }
    snapshot.hwnd = caretHwnd;

    if (caretHwnd != nullptr) {
        const UINT dpi = ::GetDpiForWindow(caretHwnd);
        snapshot.dpi = (dpi > 0) ? dpi : USER_DEFAULT_SCREEN_DPI;
    }

    if (info.hwndCaret != nullptr && IsRectValid(info.rcCaret)) {
        POINT topLeft{info.rcCaret.left, info.rcCaret.top};
        POINT bottomRight{info.rcCaret.right, info.rcCaret.bottom};
        ::ClientToScreen(info.hwndCaret, &topLeft);
        ::ClientToScreen(info.hwndCaret, &bottomRight);
        snapshot.rect = RECT{topLeft.x, topLeft.y, bottomRight.x, bottomRight.y};
        snapshot.valid = true;
    }

    return snapshot;
}

} // namespace

EditSession::EditSession(
    TextService* textService,
    ITfContext* context,
    EditOperation operation,
    std::wstring text,
    std::uint16_t cursorPos,
    bool queryCaret) noexcept
    : m_textService(textService),
      m_context(context),
      m_operation(operation),
      m_text(std::move(text)),
      m_cursorPos(cursorPos),
      m_queryCaret(queryCaret) {
    DllAddRef();
}

EditSession::~EditSession() noexcept {
    DllRelease();
}

STDMETHODIMP EditSession::QueryInterface(REFIID riid, void** ppvObj) noexcept {
    if (ppvObj == nullptr) {
        return E_POINTER;
    }
    *ppvObj = nullptr;

    if (IsEqualIID(riid, IID_IUnknown) || IsEqualIID(riid, IID_ITfEditSession)) {
        *ppvObj = static_cast<ITfEditSession*>(this);
        AddRef();
        return S_OK;
    }

    return E_NOINTERFACE;
}

STDMETHODIMP_(ULONG) EditSession::AddRef() noexcept {
    return m_refCount.fetch_add(1, std::memory_order_relaxed) + 1;
}

STDMETHODIMP_(ULONG) EditSession::Release() noexcept {
    const ULONG remaining = m_refCount.fetch_sub(1, std::memory_order_acq_rel) - 1;
    if (remaining == 0) {
        delete this;
    }
    return remaining;
}

STDMETHODIMP EditSession::DoEditSession(TfEditCookie ec) noexcept {
    if (!m_context || !m_textService) {
        return E_UNEXPECTED;
    }

    try {
        HRESULT hr = S_OK;
        switch (m_operation) {
        case EditOperation::UpdateComposition:
            hr = ApplyUpdateComposition(ec);
            break;
        case EditOperation::CommitText:
            hr = ApplyCommitText(ec);
            break;
        case EditOperation::ClearComposition:
            hr = ApplyClearComposition(ec);
            break;
        case EditOperation::EndCompositionKeepText:
            hr = ApplyEndCompositionKeepText(ec);
            break;
        case EditOperation::QueryCaretRect:
        case EditOperation::AsyncQueryCaretRect:
            break;
        }

        if (m_queryCaret ||
            m_operation == EditOperation::QueryCaretRect ||
            m_operation == EditOperation::AsyncQueryCaretRect) {
            Microsoft::WRL::ComPtr<ITfComposition> activeComp = m_textService->ActiveComposition();
            bool noLayout = false;
            m_caret = CollectCaretSnapshot(ec, m_context.Get(), activeComp.Get(), noLayout);
            m_caretNoLayout = noLayout;

            if (m_operation == EditOperation::AsyncQueryCaretRect) {
                // Async layout-change retry sends the caret rect directly once retrieved.
                // Do not re-arm m_pendingCaretUpdate here to avoid spin loops on hosts
                // that repeatedly report TF_E_NOLAYOUT.
                if (m_caret.valid) {
                    m_textService->SendCaretUpdateIfValid(m_caret);
                }
            } else if (noLayout) {
                m_textService->SetPendingCaretUpdate(true);
            } else if (m_caret.valid) {
                m_textService->SetPendingCaretUpdate(false);
            }
        }

        return hr;
    } catch (...) {
        return E_FAIL;
    }
}

CaretSnapshot EditSession::CollectCaretSnapshot(
    TfEditCookie ec,
    ITfContext* context,
    ITfComposition* composition,
    bool& outNoLayout) noexcept {
    outNoLayout = false;

    if (context == nullptr) {
        return FallbackGuiThreadCaret(nullptr);
    }

    Microsoft::WRL::ComPtr<ITfContextView> view;
    if (FAILED(context->GetActiveView(&view)) || !view) {
        return FallbackGuiThreadCaret(nullptr);
    }

    HWND viewHwnd = nullptr;
    (void)view->GetWnd(&viewHwnd);

    Microsoft::WRL::ComPtr<ITfRange> anchorRange;
    if (composition != nullptr) {
        // Anchor to composition start (acpStart) so the candidate window stays steady
        // instead of shifting right on every typed character.
        Microsoft::WRL::ComPtr<ITfRange> compRange;
        if (SUCCEEDED(composition->GetRange(&compRange)) && compRange) {
            if (SUCCEEDED(compRange->Clone(&anchorRange)) && anchorRange) {
                if (SUCCEEDED(anchorRange->Collapse(ec, TF_ANCHOR_START))) {
                    LONG shifted = 0;
                    (void)anchorRange->ShiftEnd(ec, 1, &shifted, nullptr);
                } else {
                    anchorRange.Reset();
                }
            }
        }
    }

    if (!anchorRange) {
        TF_SELECTION selection{};
        ULONG fetched = 0;
        const HRESULT selHr = context->GetSelection(ec, TF_DEFAULT_SELECTION, 1, &selection, &fetched);
        if (SUCCEEDED(selHr) && fetched == 1 && selection.range != nullptr) {
            anchorRange.Attach(selection.range);
            (void)anchorRange->Collapse(ec, TF_ANCHOR_START);
        }
    }

    if (anchorRange) {
        RECT textRect{};
        BOOL clipped = FALSE;
        const HRESULT extHr = view->GetTextExt(ec, anchorRange.Get(), &textRect, &clipped);
        if (extHr == TF_E_NOLAYOUT) {
            // Defer caret query to ITfTextLayoutSink::OnLayoutChange without blocking.
            outNoLayout = true;
            return CaretSnapshot{};
        }
        if (SUCCEEDED(extHr) && IsRectValid(textRect)) {
            CaretSnapshot snapshot{};
            snapshot.rect = textRect;
            snapshot.hwnd = viewHwnd;
            if (viewHwnd != nullptr) {
                const UINT dpi = ::GetDpiForWindow(viewHwnd);
                snapshot.dpi = (dpi > 0) ? dpi : USER_DEFAULT_SCREEN_DPI;
            }
            snapshot.valid = true;
            return snapshot;
        }
    }

    return FallbackGuiThreadCaret(viewHwnd);
}

HRESULT EditSession::EnsureComposition(TfEditCookie ec, ITfComposition** outComposition) noexcept {
    if (outComposition == nullptr) {
        return E_POINTER;
    }
    *outComposition = nullptr;

    Microsoft::WRL::ComPtr<ITfComposition> existing = m_textService->ActiveComposition();
    if (existing) {
        *outComposition = existing.Detach();
        return S_OK;
    }

    Microsoft::WRL::ComPtr<ITfContextComposition> contextComposition;
    HRESULT hr = m_context.As(&contextComposition);
    if (FAILED(hr) || !contextComposition) {
        return FAILED(hr) ? hr : E_NOINTERFACE;
    }

    Microsoft::WRL::ComPtr<ITfInsertAtSelection> insertAtSelection;
    hr = m_context.As(&insertAtSelection);
    if (FAILED(hr) || !insertAtSelection) {
        return FAILED(hr) ? hr : E_NOINTERFACE;
    }

    Microsoft::WRL::ComPtr<ITfRange> selectionRange;
    hr = insertAtSelection->InsertTextAtSelection(ec, TF_IAS_QUERYONLY, nullptr, 0, &selectionRange);
    if (FAILED(hr) || !selectionRange) {
        return FAILED(hr) ? hr : E_FAIL;
    }

    Microsoft::WRL::ComPtr<ITfComposition> newComposition;
    hr = contextComposition->StartComposition(
        ec,
        selectionRange.Get(),
        static_cast<ITfCompositionSink*>(m_textService.Get()),
        &newComposition);
    if (FAILED(hr) || !newComposition) {
        return FAILED(hr) ? hr : E_FAIL;
    }

    m_textService->SetActiveComposition(newComposition.Get());
    *outComposition = newComposition.Detach();
    return S_OK;
}

HRESULT EditSession::MoveCaretToOffset(
    TfEditCookie ec,
    ITfRange* baseRange,
    std::uint16_t offset) noexcept {
    if (baseRange == nullptr) {
        return E_POINTER;
    }

    Microsoft::WRL::ComPtr<ITfRange> caretRange;
    HRESULT hr = baseRange->Clone(&caretRange);
    if (FAILED(hr) || !caretRange) {
        return FAILED(hr) ? hr : E_FAIL;
    }

    hr = caretRange->Collapse(ec, TF_ANCHOR_START);
    if (FAILED(hr)) {
        return hr;
    }

    LONG shifted = 0;
    const LONG delta = static_cast<LONG>(offset);
    hr = caretRange->ShiftStart(ec, delta, &shifted, nullptr);
    if (FAILED(hr)) {
        return hr;
    }
    hr = caretRange->Collapse(ec, TF_ANCHOR_START);
    if (FAILED(hr)) {
        return hr;
    }

    TF_SELECTION selection{};
    selection.range = caretRange.Get();
    selection.style.ase = TF_AE_NONE;
    selection.style.fInterimChar = FALSE;
    return m_context->SetSelection(ec, 1, &selection);
}

HRESULT EditSession::ApplyUpdateComposition(TfEditCookie ec) noexcept {
    Microsoft::WRL::ComPtr<ITfComposition> composition;
    HRESULT hr = EnsureComposition(ec, &composition);
    if (FAILED(hr) || !composition) {
        return FAILED(hr) ? hr : E_FAIL;
    }

    Microsoft::WRL::ComPtr<ITfRange> range;
    hr = composition->GetRange(&range);
    if (FAILED(hr) || !range) {
        return FAILED(hr) ? hr : E_FAIL;
    }

    if (m_text.size() > static_cast<std::size_t>(std::numeric_limits<LONG>::max())) {
        return E_INVALIDARG;
    }

    hr = range->SetText(ec, 0, m_text.c_str(), static_cast<LONG>(m_text.size()));
    if (FAILED(hr)) {
        return hr;
    }

    const std::size_t clampedCursor =
        std::min<std::size_t>(static_cast<std::size_t>(m_cursorPos), m_text.size());
    return MoveCaretToOffset(ec, range.Get(), static_cast<std::uint16_t>(clampedCursor));
}

HRESULT EditSession::ApplyCommitText(TfEditCookie ec) noexcept {
    Microsoft::WRL::ComPtr<ITfComposition> composition = m_textService->ActiveComposition();
    if (!composition && !m_text.empty()) {
        const HRESULT ensureHr = EnsureComposition(ec, &composition);
        if (FAILED(ensureHr)) {
            return ensureHr;
        }
    }

    if (!composition) {
        return S_OK;
    }

    Microsoft::WRL::ComPtr<ITfRange> range;
    HRESULT hr = composition->GetRange(&range);
    if (FAILED(hr) || !range) {
        return FAILED(hr) ? hr : E_FAIL;
    }

    if (m_text.size() > static_cast<std::size_t>(std::numeric_limits<LONG>::max())) {
        return E_INVALIDARG;
    }

    hr = range->SetText(ec, 0, m_text.c_str(), static_cast<LONG>(m_text.size()));
    if (FAILED(hr)) {
        return hr;
    }

    Microsoft::WRL::ComPtr<ITfRange> endRange;
    if (SUCCEEDED(range->Clone(&endRange)) && endRange) {
        if (SUCCEEDED(endRange->Collapse(ec, TF_ANCHOR_END))) {
            TF_SELECTION selection{};
            selection.range = endRange.Get();
            selection.style.ase = TF_AE_NONE;
            selection.style.fInterimChar = FALSE;
            (void)m_context->SetSelection(ec, 1, &selection);
        }
    }

    hr = composition->EndComposition(ec);
    m_textService->SetActiveComposition(nullptr);
    return hr;
}

HRESULT EditSession::ApplyClearComposition(TfEditCookie ec) noexcept {
    Microsoft::WRL::ComPtr<ITfComposition> composition = m_textService->ActiveComposition();
    if (!composition) {
        return S_OK;
    }

    Microsoft::WRL::ComPtr<ITfRange> range;
    if (SUCCEEDED(composition->GetRange(&range)) && range) {
        (void)range->SetText(ec, 0, L"", 0);
        if (SUCCEEDED(range->Collapse(ec, TF_ANCHOR_START))) {
            TF_SELECTION selection{};
            selection.range = range.Get();
            selection.style.ase = TF_AE_NONE;
            selection.style.fInterimChar = FALSE;
            (void)m_context->SetSelection(ec, 1, &selection);
        }
    }

    const HRESULT hr = composition->EndComposition(ec);
    m_textService->SetActiveComposition(nullptr);
    return hr;
}

HRESULT EditSession::ApplyEndCompositionKeepText(TfEditCookie ec) noexcept {
    Microsoft::WRL::ComPtr<ITfComposition> composition = m_textService->ActiveComposition();
    if (!composition) {
        m_textService->SetActiveComposition(nullptr);
        return S_OK;
    }

    Microsoft::WRL::ComPtr<ITfRange> range;
    if (SUCCEEDED(composition->GetRange(&range)) && range) {
        Microsoft::WRL::ComPtr<ITfRange> endRange;
        if (SUCCEEDED(range->Clone(&endRange)) && endRange) {
            if (SUCCEEDED(endRange->Collapse(ec, TF_ANCHOR_END))) {
                TF_SELECTION selection{};
                selection.range = endRange.Get();
                selection.style.ase = TF_AE_NONE;
                selection.style.fInterimChar = FALSE;
                (void)m_context->SetSelection(ec, 1, &selection);
            }
        }
    }

    const HRESULT hr = composition->EndComposition(ec);
    m_textService->SetActiveComposition(nullptr);
    return hr;
}

} // namespace hallelujah::tsf
