#pragma once

#include <windows.h>
#include <msctf.h>
#include <wrl/client.h>

#include <atomic>
#include <cstdint>
#include <string>

namespace hallelujah::tsf {

class TextService;

struct CaretSnapshot {
    RECT rect{};
    UINT dpi = USER_DEFAULT_SCREEN_DPI;
    HWND hwnd = nullptr;
    bool valid = false;
};

enum class EditOperation {
    UpdateComposition,
    CommitText,
    ClearComposition,
    EndCompositionKeepText,
    QueryCaretRect,
    AsyncQueryCaretRect,
};

// RAII COM edit session for TSF composition manipulation and caret inspection.
class EditSession final : public ITfEditSession {
public:
    EditSession(
        TextService* textService,
        ITfContext* context,
        EditOperation operation,
        std::wstring text = {},
        std::uint16_t cursorPos = 0,
        bool queryCaret = false) noexcept;

    ~EditSession() noexcept;

    EditSession(const EditSession&) = delete;
    EditSession& operator=(const EditSession&) = delete;

    // IUnknown
    STDMETHODIMP QueryInterface(REFIID riid, void** ppvObj) noexcept override;
    STDMETHODIMP_(ULONG) AddRef() noexcept override;
    STDMETHODIMP_(ULONG) Release() noexcept override;

    // ITfEditSession
    STDMETHODIMP DoEditSession(TfEditCookie ec) noexcept override;

    const CaretSnapshot& Caret() const noexcept { return m_caret; }
    bool CaretNeedsLayoutRetry() const noexcept { return m_caretNoLayout; }
    bool TextWritten() const noexcept { return m_textWritten; }

    // Queries caret bounds anchored at composition start (acpStart) when composing,
    // via ITfContextView::GetTextExt with GetGUIThreadInfo fallback when not TF_E_NOLAYOUT.
    static CaretSnapshot CollectCaretSnapshot(
        TfEditCookie ec,
        ITfContext* context,
        ITfComposition* composition,
        bool& outNoLayout) noexcept;

private:
    HRESULT ApplyUpdateComposition(TfEditCookie ec) noexcept;
    HRESULT ApplyCommitText(TfEditCookie ec) noexcept;
    HRESULT ApplyClearComposition(TfEditCookie ec) noexcept;
    HRESULT ApplyEndCompositionKeepText(TfEditCookie ec) noexcept;
    HRESULT EnsureComposition(TfEditCookie ec, ITfComposition** outComposition) noexcept;
    HRESULT MoveCaretToOffset(TfEditCookie ec, ITfRange* baseRange, std::uint16_t offset) noexcept;

    std::atomic<ULONG> m_refCount{1};
    Microsoft::WRL::ComPtr<TextService> m_textService;
    Microsoft::WRL::ComPtr<ITfContext> m_context;
    Microsoft::WRL::ComPtr<ITfComposition> m_target;
    bool m_textWritten = false;
    EditOperation m_operation;
    std::wstring m_text;
    std::uint16_t m_cursorPos = 0;
    bool m_queryCaret = false;
    bool m_caretNoLayout = false;
    CaretSnapshot m_caret{};
};

} // namespace hallelujah::tsf
