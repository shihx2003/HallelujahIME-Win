#include "text_service.hpp"
#include "key_policy.hpp"
#include "tsf_logger.hpp"

#include <utility>
#include <variant>

namespace hallelujah::tsf {

namespace {

bool IsKeyDownInState(const BYTE keyState[256], int vk) noexcept {
    return (keyState[vk] & 0x80) != 0;
}

std::uint8_t ExtractModifiersFromState(const BYTE keyState[256]) noexcept {
    std::uint8_t mods = protocol::key_modifiers::kNone;
    if (IsKeyDownInState(keyState, VK_SHIFT) ||
        IsKeyDownInState(keyState, VK_LSHIFT) ||
        IsKeyDownInState(keyState, VK_RSHIFT)) {
        mods |= protocol::key_modifiers::kShift;
    }
    if (IsKeyDownInState(keyState, VK_CONTROL) ||
        IsKeyDownInState(keyState, VK_LCONTROL) ||
        IsKeyDownInState(keyState, VK_RCONTROL)) {
        mods |= protocol::key_modifiers::kCtrl;
    }
    if (IsKeyDownInState(keyState, VK_MENU) ||
        IsKeyDownInState(keyState, VK_LMENU) ||
        IsKeyDownInState(keyState, VK_RMENU)) {
        mods |= protocol::key_modifiers::kAlt;
    }
    if ((keyState[VK_CAPITAL] & 0x01) != 0) {
        mods |= protocol::key_modifiers::kCaps;
    }
    if (IsKeyDownInState(keyState, VK_LWIN) ||
        IsKeyDownInState(keyState, VK_RWIN)) {
        mods |= protocol::key_modifiers::kWin;
    }
    return mods;
}

std::uint32_t TranslateUnicodeScalar(
    UINT vk,
    UINT scanCode,
    const BYTE keyState[256]) noexcept {
    // ToUnicodeEx requires a non-const keyState buffer on the Win32 signature.
    BYTE localState[256];
    for (int i = 0; i < 256; ++i) {
        localState[i] = keyState[i];
    }

    // Flag bit 2 (0x4) preserves kernel dead-key state on Windows 10 1607+ / Win11.
    wchar_t utf16[4] = {};
    const int count = ::ToUnicodeEx(
        vk,
        scanCode,
        localState,
        utf16,
        static_cast<int>(sizeof(utf16) / sizeof(utf16[0])),
        0x4u,
        ::GetKeyboardLayout(0));
    if (count <= 0) {
        return 0;
    }

    if (count >= 2 &&
        utf16[0] >= 0xD800 && utf16[0] <= 0xDBFF &&
        utf16[1] >= 0xDC00 && utf16[1] <= 0xDFFF) {
        const std::uint32_t high = static_cast<std::uint32_t>(utf16[0] - 0xD800);
        const std::uint32_t low = static_cast<std::uint32_t>(utf16[1] - 0xDC00);
        return 0x10000u + ((high << 10) | low);
    }

    return static_cast<std::uint32_t>(utf16[0]);
}

bool IsNavigationOrFunctionKey(UINT vk) noexcept {
    if (vk >= VK_F1 && vk <= VK_F24) {
        return true;
    }
    switch (vk) {
    case VK_TAB:
    case VK_HOME:
    case VK_END:
    case VK_DELETE:
    case VK_INSERT:
        return true;
    default:
        return false;
    }
}

// Purely local read-only key interest check for OnTestKeyDown/OnKeyDown.
// Never sends KeyEvent IPC or mutates backend state.
bool ShouldEatKeyLocal(
    bool isComposing,
    UINT vk,
    UINT scanCode,
    const BYTE keyState[256],
    std::uint8_t modifiers) noexcept {
    const bool hasAlt = (modifiers & protocol::key_modifiers::kAlt) != 0;
    const bool hasWin = (modifiers & protocol::key_modifiers::kWin) != 0;
    const bool hasCtrl = (modifiers & protocol::key_modifiers::kCtrl) != 0;

    // Never intercept ALT or WIN combinations.
    if (hasAlt || hasWin) {
        return false;
    }

    if (hasCtrl) {
        return vk == VK_OEM_3 || (isComposing && IsCancelChord(vk, modifiers));
    }

    // When not composing, only intercept ASCII letters (A-Z) with no Ctrl/Alt/Win.
    // All other keys (Space, Enter, Backspace, Esc, arrows, digits, punctuation,
    // Tab, Home/End, F-keys) stay native with zero IPC latency.
    if (!isComposing) {
        return (vk >= 'A' && vk <= 'Z');
    }

    if (IsNavigationOrFunctionKey(vk)) {
        return false;
    }

    if ((vk >= 'A' && vk <= 'Z') || (vk >= '0' && vk <= '9')) {
        return true;
    }

    switch (vk) {
    case VK_PRIOR:
    case VK_NEXT:
    case VK_SPACE:
    case VK_RETURN:
    case VK_BACK:
    case VK_ESCAPE:
    case VK_LEFT:
    case VK_RIGHT:
    case VK_UP:
    case VK_DOWN:
        return true;
    default:
        break;
    }

    const std::uint32_t scalar = TranslateUnicodeScalar(vk, scanCode, keyState);
    return scalar >= 0x21u && scalar <= 0x7Eu;
}

protocol::KeyEventRequest BuildKeyEventRequest(
    std::uint32_t sessionId,
    WPARAM wParam,
    LPARAM lParam,
    bool isKeyDown,
    const BYTE keyState[256],
    std::uint8_t modifiers) noexcept {
    const UINT vk = static_cast<UINT>(wParam);
    const UINT scanCode = static_cast<UINT>((lParam >> 16) & 0xFF);

    protocol::KeyEventRequest req{};
    req.session_id = sessionId;
    req.vk = static_cast<std::uint16_t>(vk);
    req.scan_code = static_cast<std::uint16_t>(scanCode);
    req.modifiers = modifiers;
    req.is_key_down = isKeyDown;
    req.unicode_char = isKeyDown ? TranslateUnicodeScalar(vk, scanCode, keyState) : 0;
    return req;
}

void CaptureLiveKeyboardState(BYTE outKeyState[256], std::uint8_t& outModifiers) noexcept {
    if (::GetKeyboardState(outKeyState) == FALSE) {
        for (int i = 0; i < 256; ++i) {
            outKeyState[i] = 0;
        }
        // Fallback to GetKeyState for modifier bits if GetKeyboardState fails.
        auto copyKey = [&](int vk) noexcept {
            const SHORT state = ::GetKeyState(vk);
            BYTE value = 0;
            if ((state & 0x8000) != 0) {
                value |= 0x80;
            }
            if ((state & 0x0001) != 0) {
                value |= 0x01;
            }
            outKeyState[vk] = value;
        };
        copyKey(VK_SHIFT);
        copyKey(VK_LSHIFT);
        copyKey(VK_RSHIFT);
        copyKey(VK_CONTROL);
        copyKey(VK_LCONTROL);
        copyKey(VK_RCONTROL);
        copyKey(VK_MENU);
        copyKey(VK_LMENU);
        copyKey(VK_RMENU);
        copyKey(VK_CAPITAL);
        copyKey(VK_LWIN);
        copyKey(VK_RWIN);
    }

    outModifiers = ExtractModifiersFromState(outKeyState);
}

} // namespace

STDMETHODIMP TextService::OnSetFocus(BOOL fForeground) noexcept {
    TsfLogger::Log(
        "OnSetFocus(key) session=%u fg=%d composing=%d",
        m_sessionId,
        fForeground ? 1 : 0,
        m_isComposing ? 1 : 0);
    if (fForeground == FALSE) {
        NotifyFocusLostAndResetComposition();
    }
    return S_OK;
}

bool TextService::WantsKey(
    ITfContext* context, UINT vk, UINT scanCode, const BYTE keys[256],
    std::uint8_t modifiers) noexcept {
    if (m_bypassUntilBoundary) {
        // Native keys may only reach OnTestKeyDown. Observe boundaries here
        // without issuing edits, dispatching KeyEvent, or swallowing the delimiter.
        if (IsWordBoundary(vk, modifiers)) {
            m_bypassUntilBoundary = false;
        }
        return false;
    }
    if (m_isComposing && FinishBeforeHostKey(vk, modifiers)) {
        return true;
    }
    if (!ShouldEatKeyLocal(m_isComposing, vk, scanCode, keys, modifiers)) {
        return false;
    }
    if (m_isComposing) {
        // OnKeyDown must finish the old composition even after a caret IPC failure.
        return true;
    }
    TF_STATUS status{};
    if (!context || (SUCCEEDED(context->GetStatus(&status)) &&
                     (status.dwDynamicFlags & TF_SD_READONLY)) || !EnsureConnected(true)) {
        m_bypassUntilBoundary = IsLetterKey(vk);
        return false;
    }
    return true;
}

void TextService::FailOpen(UINT vk, std::uint8_t modifiers) noexcept {
    // Disconnect also discards the backend's speculative key. Never wait for
    // a second round trip on a failing connection.
    m_pipeClient.Disconnect();
    m_sessionActivatedSent = false;
    m_backendComposing = false;
    m_bypassUntilBoundary = !IsWordBoundary(vk, modifiers) && (m_isComposing || IsLetterKey(vk));
    FinishComposition();
}

STDMETHODIMP TextService::OnTestKeyDown(
    ITfContext* pic, WPARAM wParam, LPARAM lParam, BOOL* pfEaten) noexcept {
    if (!pfEaten) {
        return E_POINTER;
    }
    BYTE keys[256]{};
    std::uint8_t modifiers{};
    CaptureLiveKeyboardState(keys, modifiers);
    *pfEaten = WantsKey(pic, static_cast<UINT>(wParam),
        static_cast<UINT>((lParam >> 16) & 0xFF), keys, modifiers) ? TRUE : FALSE;
    return S_OK;
}

STDMETHODIMP TextService::OnKeyDown(
    ITfContext* pic, WPARAM wParam, LPARAM lParam, BOOL* pfEaten) noexcept {
    if (!pfEaten) {
        return E_POINTER;
    }
    *pfEaten = FALSE;
    const UINT vk = static_cast<UINT>(wParam);
    BYTE keys[256]{};
    std::uint8_t modifiers{};
    CaptureLiveKeyboardState(keys, modifiers);
    try {
        if (!WantsKey(pic, vk, static_cast<UINT>((lParam >> 16) & 0xFF), keys, modifiers)) {
            return S_OK;
        }
        if (m_isComposing && FinishBeforeHostKey(vk, modifiers)) {
            NotifyFocusLostAndResetComposition();
            return S_OK;
        }
        TF_STATUS status{};
        if (!pic || (m_isComposing && (pic != m_compositionContext.Get() ||
                !m_pipeClient.IsConnected() ||
                (SUCCEEDED(pic->GetStatus(&status)) && (status.dwDynamicFlags & TF_SD_READONLY))))) {
            FailOpen(vk, modifiers);
            return S_OK;
        }
        const auto req = BuildKeyEventRequest(m_sessionId, wParam, lParam, true, keys, modifiers);
        protocol::PipeResponse response;
        const auto start = TsfLogger::QpcNow();
        const bool sent = SendRequest(req, response, false);
        const auto elapsed = TsfLogger::ElapsedUs(start);
        const auto* key = sent ? std::get_if<protocol::KeyResponse>(&response) : nullptr;
        if (!key) {
            FailOpen(vk, modifiers);
            return S_OK;
        }
        if (key->action == protocol::KeyAction::UpdateComposition) {
            m_backendComposing = true;
        } else if (key->action == protocol::KeyAction::Commit ||
                   key->action == protocol::KeyAction::Clear) {
            m_backendComposing = false;
        }
        const HRESULT hr = ApplyKeyResponse(pic, *key, pfEaten);
        if (FAILED(hr)) {
            FailOpen(vk, modifiers);
        } else if (key->action == protocol::KeyAction::PassThrough && m_isComposing) {
            NotifyFocusLostAndResetComposition();
        }
        TsfLogger::Log("OnKeyDown session=%u comp=%d eaten=%d action=%u ipc_us=%lld hr=0x%08lX",
            m_sessionId, m_isComposing ? 1 : 0, *pfEaten ? 1 : 0,
            static_cast<unsigned>(key->action), static_cast<long long>(elapsed),
            static_cast<unsigned long>(hr));
    } catch (...) {
        FailOpen(vk, modifiers);
    }
    // TSF receives the consumption decision even if RequestEditSession failed.
    return S_OK;
}

STDMETHODIMP TextService::OnTestKeyUp(
    ITfContext* /*pic*/,
    WPARAM /*wParam*/,
    LPARAM /*lParam*/,
    BOOL* pfEaten) noexcept {
    if (pfEaten == nullptr) {
        return E_POINTER;
    }
    *pfEaten = FALSE;
    return S_OK;
}

STDMETHODIMP TextService::OnKeyUp(
    ITfContext* /*pic*/,
    WPARAM /*wParam*/,
    LPARAM /*lParam*/,
    BOOL* pfEaten) noexcept {
    if (pfEaten == nullptr) {
        return E_POINTER;
    }
    *pfEaten = FALSE;
    return S_OK;
}

STDMETHODIMP TextService::OnPreservedKey(
    ITfContext* /*pic*/,
    REFGUID /*rguid*/,
    BOOL* pfEaten) noexcept {
    if (pfEaten == nullptr) {
        return E_POINTER;
    }
    *pfEaten = FALSE;
    return S_OK;
}

} // namespace hallelujah::tsf
