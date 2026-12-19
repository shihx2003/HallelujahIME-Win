#include "text_service.hpp"
#include "module_state.hpp"
#include "tsf_logger.hpp"

#include <cwchar>
#include <utility>

namespace hallelujah::tsf {

namespace {
constexpr UINT kCandidateClick = WM_APP + 71;
}

// An invisible, apartment-local endpoint. The backend only posts a revision.
// No candidate text, addresses, keyboard injection or clipboard are involved.
void TextService::CreateClickWindow() noexcept {
    if (m_clickWindow || !g_hModule) return;
    wchar_t name[96]{};
    if (std::swprintf(name, 96, L"HallelujahIME.Click.%lu.%u",
                      ::GetCurrentProcessId(), m_sessionId) < 0) return;
    WNDCLASSW cls{};
    cls.hInstance = g_hModule;
    cls.lpfnWndProc = ClickWindowProc;
    cls.lpszClassName = name;
    m_clickClass = ::RegisterClassW(&cls);
    if (!m_clickClass) return;
    m_clickWindow = ::CreateWindowExW(0, MAKEINTATOM(m_clickClass), L"", 0,
        0, 0, 0, 0, HWND_MESSAGE, nullptr, g_hModule, nullptr);
    if (!m_clickWindow) {
        DestroyClickWindow();
        return;
    }
    ::SetWindowLongPtrW(m_clickWindow, GWLP_USERDATA, reinterpret_cast<LONG_PTR>(this));
}

void TextService::DestroyClickWindow() noexcept {
    if (HWND window = std::exchange(m_clickWindow, nullptr)) {
        ::SetWindowLongPtrW(window, GWLP_USERDATA, 0);
        ::DestroyWindow(window);
    }
    if (ATOM atom = std::exchange(m_clickClass, static_cast<ATOM>(0))) {
        ::UnregisterClassW(MAKEINTATOM(atom), g_hModule);
    }
}

LRESULT CALLBACK TextService::ClickWindowProc(
    HWND window, UINT message, WPARAM low, LPARAM high) noexcept {
    auto* service = reinterpret_cast<TextService*>(::GetWindowLongPtrW(window, GWLP_USERDATA));
    if (service && service->m_clickWindow == window) {
        if (message == WM_NCDESTROY) {
            service->m_clickWindow = nullptr;
            ::SetWindowLongPtrW(window, GWLP_USERDATA, 0);
        } else if (message == kCandidateClick) {
            if (!service->m_handlingClick) {
                Microsoft::WRL::ComPtr<TextService> keepAlive(service);
                service->m_handlingClick = true;
                service->HandleCandidateClick(static_cast<std::uint32_t>(low) |
                    (static_cast<std::uint64_t>(static_cast<std::uint32_t>(high)) << 32));
                service->m_handlingClick = false;
            }
            return 0;
        }
    }
    return ::DefWindowProcW(window, message, low, high);
}

bool TextService::HasCompositionFocus(ITfContext* owner, ITfComposition* composition) const noexcept {
    auto manager = m_threadMgr;
    BOOL focused = FALSE;
    Microsoft::WRL::ComPtr<ITfDocumentMgr> document;
    Microsoft::WRL::ComPtr<ITfContext> top;
    TF_STATUS status{};
    return owner && composition && manager &&
        SUCCEEDED(manager->IsThreadFocus(&focused)) && focused &&
        SUCCEEDED(manager->GetFocus(&document)) && document &&
        SUCCEEDED(document->GetTop(&top)) && top.Get() == owner &&
        SUCCEEDED(owner->GetStatus(&status)) && !(status.dwDynamicFlags & TF_SD_READONLY) &&
        m_composition.Get() == composition && m_compositionContext.Get() == owner &&
        m_backendComposing && m_pipeClient.IsConnected();
}

void TextService::HandleCandidateClick(std::uint64_t revision) noexcept {
    auto owner = m_compositionContext;
    auto composition = m_composition;
    if (!HasCompositionFocus(owner.Get(), composition.Get())) return;
    protocol::PipeResponse response;
    if (!SendRequest(protocol::TakeClickRequest{m_sessionId, revision}, response, false)) {
        FailOpen(VK_ESCAPE, 0);
        return;
    }
    const auto* key = std::get_if<protocol::KeyResponse>(&response);
    if (!key || key->action != protocol::KeyAction::Commit ||
        !HasCompositionFocus(owner.Get(), composition.Get())) return;

    BOOL written = FALSE;
    const HRESULT hr = ApplyKeyResponse(owner.Get(), *key, &written);
    TsfLogger::Log("Click session=%u written=%d hr=0x%08lX",
        m_sessionId, written ? 1 : 0, static_cast<unsigned long>(hr));
    if (m_composition && m_composition.Get() != composition.Get()) return;
    if (FAILED(hr)) {
        FailOpen(VK_ESCAPE, 0);
    } else {
        // FocusLost resets the backend and hides this panel. The host edit
        // has already completed, so no additional commit is needed.
        NotifyFocusLostAndResetComposition();
    }
}

} // namespace hallelujah::tsf
