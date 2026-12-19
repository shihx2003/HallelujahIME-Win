#include "text_service.hpp"
#include "key_policy.hpp"
#include "module_state.hpp"

#include <cstdio>
#include <cwchar>

namespace hallelujah::tsf {

// Stack-owned TSF doubles. Run real edit sessions without a registered TIP,
// a foreground editor, or a connection to the user's backend.
class Document final : public ITfContext, public ITfComposition, public ITfRange,
                       public ITfThreadMgr, public ITfDocumentMgr {
public:
    HRESULT requestResult = S_OK;
    HRESULT sessionResult = S_OK;
    HRESULT writeResult = S_OK;
    HRESULT selectionResult = S_OK;
    HRESULT endResult = S_OK;
    DWORD flags = 0;
    int ends = 0;
    int writes = 0;
    LONG length = 0;
    LONG offset = 0;
    std::wstring text;
    Microsoft::WRL::ComPtr<ITfEditSession> pending;

    STDMETHODIMP QueryInterface(REFIID, void** out) override {
        *out = nullptr;
        return E_NOINTERFACE;
    }
    STDMETHODIMP_(ULONG) AddRef() override { return 2; }
    STDMETHODIMP_(ULONG) Release() override { return 1; }
    STDMETHODIMP RequestEditSession(TfClientId, ITfEditSession* edit, DWORD mode, HRESULT* result) override {
        if (mode & TF_ES_ASYNC) {
            pending = edit;
            *result = TF_S_ASYNC;
            return S_OK;
        }
        if (FAILED(requestResult)) return requestResult;
        *result = FAILED(sessionResult) ? sessionResult : edit->DoEditSession(1);
        return S_OK;
    }
    STDMETHODIMP GetStatus(TF_STATUS* out) override {
        *out = {flags, 0};
        return S_OK;
    }
    STDMETHODIMP GetRange(ITfRange** out) override { *out = this; AddRef(); return S_OK; }
    STDMETHODIMP Clone(ITfRange** out) override { return GetRange(out); }
    STDMETHODIMP SetSelection(TfEditCookie, ULONG, const TF_SELECTION*) override { return selectionResult; }
    STDMETHODIMP EndComposition(TfEditCookie) override { ++ends; return endResult; }
    STDMETHODIMP SetText(TfEditCookie, DWORD, const WCHAR* value, LONG count) override {
        if (SUCCEEDED(writeResult)) {
            ++writes;
            length = count;
            text.assign(value, static_cast<std::size_t>(count));
        }
        return writeResult;
    }
    STDMETHODIMP ShiftEnd(TfEditCookie, LONG delta, LONG* shifted, const TF_HALTCOND*) override {
        offset = *shifted = delta;
        return S_OK;
    }
    STDMETHODIMP Collapse(TfEditCookie, TfAnchor) override { return S_OK; }
    STDMETHODIMP GetFocus(ITfDocumentMgr** out) override { *out = this; AddRef(); return S_OK; }
    STDMETHODIMP GetTop(ITfContext** out) override { *out = this; AddRef(); return S_OK; }
    STDMETHODIMP IsThreadFocus(BOOL* focused) override { *focused = TRUE; return S_OK; }

#define UNUSED_METHOD(name, ...) STDMETHODIMP name(__VA_ARGS__) override { return E_NOTIMPL; }
    UNUSED_METHOD(InWriteSession, TfClientId, BOOL*)
    UNUSED_METHOD(GetSelection, TfEditCookie, ULONG, ULONG, TF_SELECTION*, ULONG*)
    UNUSED_METHOD(GetStart, TfEditCookie, ITfRange**)
    UNUSED_METHOD(GetEnd, TfEditCookie, ITfRange**)
    UNUSED_METHOD(GetActiveView, ITfContextView**)
    UNUSED_METHOD(EnumViews, IEnumTfContextViews**)
    UNUSED_METHOD(GetProperty, REFGUID, ITfProperty**)
    UNUSED_METHOD(GetAppProperty, REFGUID, ITfReadOnlyProperty**)
    UNUSED_METHOD(TrackProperties, const GUID**, ULONG, const GUID**, ULONG, ITfReadOnlyProperty**)
    UNUSED_METHOD(EnumProperties, IEnumTfProperties**)
    UNUSED_METHOD(GetDocumentMgr, ITfDocumentMgr**)
    UNUSED_METHOD(CreateRangeBackup, TfEditCookie, ITfRange*, ITfRangeBackup**)
    UNUSED_METHOD(ShiftStart, TfEditCookie, ITfRange*)
    UNUSED_METHOD(ShiftEnd, TfEditCookie, ITfRange*)
    UNUSED_METHOD(GetText, TfEditCookie, DWORD, WCHAR*, ULONG, ULONG*)
    UNUSED_METHOD(GetFormattedText, TfEditCookie, IDataObject**)
    UNUSED_METHOD(GetEmbedded, TfEditCookie, REFGUID, REFIID, IUnknown**)
    UNUSED_METHOD(InsertEmbedded, TfEditCookie, DWORD, IDataObject*)
    UNUSED_METHOD(ShiftStart, TfEditCookie, LONG, LONG*, const TF_HALTCOND*)
    UNUSED_METHOD(ShiftStartToRange, TfEditCookie, ITfRange*, TfAnchor)
    UNUSED_METHOD(ShiftEndToRange, TfEditCookie, ITfRange*, TfAnchor)
    UNUSED_METHOD(ShiftStartRegion, TfEditCookie, TfShiftDir, BOOL*)
    UNUSED_METHOD(ShiftEndRegion, TfEditCookie, TfShiftDir, BOOL*)
    UNUSED_METHOD(IsEmpty, TfEditCookie, BOOL*)
    UNUSED_METHOD(IsEqualStart, TfEditCookie, ITfRange*, TfAnchor, BOOL*)
    UNUSED_METHOD(IsEqualEnd, TfEditCookie, ITfRange*, TfAnchor, BOOL*)
    UNUSED_METHOD(CompareStart, TfEditCookie, ITfRange*, TfAnchor, LONG*)
    UNUSED_METHOD(CompareEnd, TfEditCookie, ITfRange*, TfAnchor, LONG*)
    UNUSED_METHOD(AdjustForInsert, TfEditCookie, ULONG, BOOL*)
    UNUSED_METHOD(GetGravity, TfGravity*, TfGravity*)
    UNUSED_METHOD(SetGravity, TfEditCookie, TfGravity, TfGravity)
    UNUSED_METHOD(GetContext, ITfContext**)
    UNUSED_METHOD(Activate, TfClientId*)
    UNUSED_METHOD(Deactivate, void)
    UNUSED_METHOD(CreateDocumentMgr, ITfDocumentMgr**)
    UNUSED_METHOD(EnumDocumentMgrs, IEnumTfDocumentMgrs**)
    UNUSED_METHOD(SetFocus, ITfDocumentMgr*)
    UNUSED_METHOD(AssociateFocus, HWND, ITfDocumentMgr*, ITfDocumentMgr**)
    UNUSED_METHOD(GetFunctionProvider, REFCLSID, ITfFunctionProvider**)
    UNUSED_METHOD(EnumFunctionProviders, IEnumTfFunctionProviders**)
    UNUSED_METHOD(GetGlobalCompartment, ITfCompartmentMgr**)
    UNUSED_METHOD(CreateContext, TfClientId, DWORD, IUnknown*, ITfContext**, TfEditCookie*)
    UNUSED_METHOD(Push, ITfContext*)
    UNUSED_METHOD(Pop, DWORD)
    UNUSED_METHOD(GetBase, ITfContext**)
    UNUSED_METHOD(EnumContexts, IEnumTfContexts**)
#undef UNUSED_METHOD
};

#define CHECK(condition) do { if (!(condition)) { \
    std::fprintf(stderr, "line %d: %s\n", __LINE__, #condition); return 1; \
} } while (false)

struct TextServiceTest {
    // Called by the Rust test server on a private, per-test pipe. Both the
    // window notification and the pull use production code in separate processes.
    static int ClickRoundTrip(const wchar_t* pipe) {
        Document doc;
        TextService service;
        service.m_threadMgr = &doc;
        service.m_clientId = 1;
        service.m_sessionId = 1;
        g_hModule = ::GetModuleHandleW(nullptr);
        service.CreateClickWindow();
        CHECK(service.m_clickWindow);
        CHECK(service.m_pipeClient.Connect(pipe, 1000));
        protocol::PipeResponse reply;
        CHECK(service.SendRequest(protocol::SessionActivateRequest{
            1, ::GetCurrentProcessId(), "TsfRegression.exe"}, reply, false));
        for (const char ch : std::string("alg")) {
            protocol::KeyEventRequest key{};
            key.session_id = 1;
            key.vk = static_cast<std::uint16_t>(ch - 'a' + 'A');
            key.unicode_char = static_cast<std::uint32_t>(ch);
            key.is_key_down = true;
            CHECK(service.SendRequest(key, reply, false));
        }
        service.SetActiveComposition(&doc, &doc);
        service.m_backendComposing = true;
        const auto end = ::GetTickCount64() + 4000;
        MSG msg{};
        while (service.IsComposing() && ::GetTickCount64() < end) {
            if (::PeekMessageW(&msg, service.m_clickWindow, 0, 0, PM_REMOVE)) {
                ::DispatchMessageW(&msg);
            } else {
                ::Sleep(1);
            }
        }
        CHECK(!service.IsComposing() && !service.m_backendComposing);
        CHECK(doc.writes == 1 && doc.ends == 1 && doc.text == L"algorithm ");
        return 0;
    }

    static int Run() {
        using namespace protocol::key_modifiers;
        Document doc, other;
        TextService service;
        service.m_clientId = 1;
        service.m_sessionId = 1;
        g_hModule = ::GetModuleHandleW(nullptr);
        service.CreateClickWindow();
        CHECK(service.m_clickWindow != nullptr);
        wchar_t name[96]{};
        std::swprintf(name, 96, L"HallelujahIME.Click.%lu.1", ::GetCurrentProcessId());
        CHECK(::FindWindowExW(HWND_MESSAGE, nullptr, name, nullptr) == service.m_clickWindow);
        const std::vector<std::uint8_t> golden{
            12,0,0,0,1,7,1,0,0,0,0x88,0x77,0x66,0x55,0x44,0x33,0x22,0x11};
        const protocol::TakeClickRequest click{1, 0x1122334455667788ull};
        std::vector<std::uint8_t> frame;
        CHECK(protocol::EncodeRequest(click, frame) && frame == golden);
        const auto decoded = protocol::DecodeRequest(frame);
        CHECK(decoded && std::get<protocol::TakeClickRequest>(*decoded).revision == click.revision);
        // No focused manager or matching pipe. A window message alone cannot edit.
        service.SetActiveComposition(&doc, &doc);
        ::SendMessageW(service.m_clickWindow, WM_APP + 71, 1, 0);
        CHECK(doc.writes == 0 && service.IsComposing());
        service.SetActiveComposition(nullptr);
        service.DestroyClickWindow();
        CHECK(!::FindWindowExW(HWND_MESSAGE, nullptr, name, nullptr));
        g_hModule = nullptr;
        BYTE keys[256]{};
        CHECK(GetCurrentProcessBasenameUtf8() == "TsfRegression.exe");
        CHECK(!service.WantsKey(&doc, VK_BACK, 0, keys, kCtrl));
        doc.flags = TF_SD_READONLY;
        CHECK(!service.WantsKey(&doc, 'R', 0, keys, 0));
        CHECK(service.m_bypassUntilBoundary);
        doc.flags = 0;
        CHECK(!service.WantsKey(&doc, 'E', 0, keys, 0));
        CHECK(!service.WantsKey(&doc, VK_SHIFT, 0, keys, kShift));
        CHECK(service.m_bypassUntilBoundary);
        CHECK(!service.WantsKey(&doc, VK_SPACE, 0, keys, 0));
        CHECK(!service.m_bypassUntilBoundary);
        CHECK(IsWordBoundary(VK_OEM_PERIOD, 0));

        service.SetActiveComposition(&doc, &doc);
        CHECK(service.WantsKey(&doc, VK_BACK, 0, keys, kCtrl));
        CHECK(IsCancelChord('Z', kCtrl));
        CHECK(!IsCancelChord('Z', kCtrl | kShift));
        CHECK(FinishBeforeHostKey('V', kCtrl));
        CHECK(!FinishBeforeHostKey(VK_CONTROL, kCtrl));
        CHECK(service.WantsKey(&doc, VK_NEXT, 0, keys, 0));
        const protocol::KeyResponse update{protocol::KeyAction::UpdateComposition, "abc", 3, false};
        BOOL eaten = TRUE;
        doc.sessionResult = TF_E_READONLY;
        CHECK(FAILED(service.ApplyKeyResponse(&doc, update, &eaten)) && !eaten);
        doc.sessionResult = S_OK;
        doc.requestResult = TF_E_SYNCHRONOUS;
        CHECK(FAILED(service.ApplyKeyResponse(&doc, update, &eaten)) && !eaten);
        doc.requestResult = S_OK;
        doc.writeResult = E_FAIL;
        CHECK(FAILED(service.ApplyKeyResponse(&doc, update, &eaten)) && !eaten);
        CHECK(doc.writes == 0);
        doc.writeResult = S_OK;
        doc.selectionResult = E_FAIL;
        CHECK(FAILED(service.ApplyKeyResponse(&doc, update, &eaten)) && eaten);
        CHECK(doc.writes == 1 && doc.offset == 3);
        doc.selectionResult = S_OK;
        CHECK(FAILED(service.ApplyKeyResponse(&other, update, &eaten)) && !eaten);
        CHECK(other.writes == 0);

        doc.requestResult = TF_E_SYNCHRONOUS;
        service.NotifyFocusLostAndResetComposition();
        CHECK(doc.pending && !service.IsComposing());
        service.SetActiveComposition(&other, &other);
        CHECK(SUCCEEDED(doc.pending->DoEditSession(1)));
        doc.pending.Reset();
        service.OnCompositionTerminated(1, &doc);
        CHECK(doc.ends == 1 && other.ends == 0 && service.CompositionContext() == &other);
        const protocol::KeyResponse clear{protocol::KeyAction::Clear, {}, 0, false};
        other.writeResult = E_FAIL;
        CHECK(FAILED(service.ApplyKeyResponse(&other, clear, &eaten)) && !eaten);
        other.writeResult = S_OK;
        CHECK(SUCCEEDED(service.ApplyKeyResponse(&other, clear, &eaten)) && eaten);
        CHECK(other.writes == 1 && !other.length && other.ends == 1 && !service.IsComposing());
        service.SetActiveComposition(&other, &other);
        other.endResult = E_FAIL;
        const protocol::KeyResponse commit{protocol::KeyAction::Commit, "abc ", 0, false};
        CHECK(FAILED(service.ApplyKeyResponse(&other, commit, &eaten)) && eaten);
        other.endResult = S_OK;
        service.FailOpen(VK_SPACE, 0);
        CHECK(!service.IsComposing() && other.writes == 2);
        std::puts("TSF edit, focus, bypass, shortcuts and host detection passed");
        return 0;
    }
};
} // namespace hallelujah::tsf

int wmain(int argc, wchar_t** argv) {
    if (argc == 3 && std::wcscmp(argv[1], L"--click-test") == 0) {
        return hallelujah::tsf::TextServiceTest::ClickRoundTrip(argv[2]);
    }
    return hallelujah::tsf::TextServiceTest::Run();
}
