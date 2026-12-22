//! Programmatic Win32 modeless Preferences window (Plan A Fluent Left-Sidebar Workbench).
//!
//! Uses Direct2D 1.1 / DirectWrite for chrome, live preview, controls, and table rendering,
//! paired with three cleanly framed native Win32 `EDIT` controls on the Substitutions page.

pub mod model;
mod paint;

use std::cell::{Cell, RefCell};
use std::ffi::c_void;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::Sender;

use windows::core::{w, Interface, Result as WinResult, HSTRING};
use windows::Win32::Foundation::{
    COLORREF, D2DERR_RECREATE_TARGET, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM,
};
use windows::Win32::Graphics::Direct2D::Common::{
    D2D1_ALPHA_MODE_IGNORE, D2D1_PIXEL_FORMAT, D2D_SIZE_U,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1CreateFactory, ID2D1DCRenderTarget, ID2D1Factory, ID2D1HwndRenderTarget, ID2D1RenderTarget,
    D2D1_FACTORY_OPTIONS, D2D1_FACTORY_TYPE_SINGLE_THREADED, D2D1_FEATURE_LEVEL_DEFAULT,
    D2D1_HWND_RENDER_TARGET_PROPERTIES, D2D1_PRESENT_OPTIONS_NONE, D2D1_RENDER_TARGET_PROPERTIES,
    D2D1_RENDER_TARGET_TYPE_DEFAULT, D2D1_RENDER_TARGET_USAGE_NONE,
    D2D1_TEXT_ANTIALIAS_MODE_CLEARTYPE,
};
use windows::Win32::Graphics::Dwm::{
    DwmSetWindowAttribute, DWMWA_BORDER_COLOR, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND,
    DWM_WINDOW_CORNER_PREFERENCE,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Gdi::{
    BeginPaint, CreateCompatibleDC, CreateDIBSection, CreateFontW, CreateSolidBrush, DeleteDC,
    DeleteObject, EndPaint, GetMonitorInfoW, InvalidateRect, MonitorFromPoint, SelectObject,
    SetBkColor, SetTextColor, UpdateWindow, BITMAPINFO, BITMAPINFOHEADER, BI_RGB,
    CLEARTYPE_QUALITY, DIB_RGB_COLORS, HBRUSH, HDC, HFONT, HGDIOBJ, MONITORINFO,
    MONITOR_DEFAULTTONEAREST, PAINTSTRUCT,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Controls::{EM_LIMITTEXT, EM_SETCUEBANNER};
use windows::Win32::UI::HiDpi::{AdjustWindowRectExForDpi, GetDpiForWindow};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetFocus, GetKeyState, ReleaseCapture, SetCapture, SetFocus, TrackMouseEvent, TME_LEAVE,
    TRACKMOUSEEVENT, VK_DOWN, VK_ESCAPE, VK_LEFT, VK_RETURN, VK_RIGHT, VK_SHIFT, VK_SPACE, VK_TAB,
    VK_UP,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CallWindowProcW, CreateWindowExW, DefWindowProcW, DestroyWindow, GetClientRect,
    GetWindowLongPtrW, GetWindowTextLengthW, GetWindowTextW, IsIconic, IsWindowVisible,
    LoadCursorW, MoveWindow, RegisterClassW, SendMessageW, SetCursor, SetForegroundWindow,
    SetWindowLongPtrW, SetWindowPos, SetWindowTextW, ShowWindow, CS_DBLCLKS, CS_HREDRAW,
    CS_VREDRAW, EN_CHANGE, EN_KILLFOCUS, EN_SETFOCUS, ES_AUTOHSCROLL, GWLP_USERDATA, GWLP_WNDPROC,
    HMENU, ICON_BIG, ICON_SMALL, IDC_ARROW, IDC_HAND, IDC_IBEAM, MSG, SWP_NOACTIVATE, SWP_NOZORDER,
    SW_HIDE, SW_RESTORE, SW_SHOW, WM_ACTIVATE, WM_CAPTURECHANGED, WM_CHAR, WM_CLOSE, WM_COMMAND,
    WM_CTLCOLOREDIT, WM_DPICHANGED, WM_ERASEBKGND, WM_KEYDOWN, WM_LBUTTONDBLCLK, WM_LBUTTONDOWN,
    WM_LBUTTONUP, WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_NCDESTROY, WM_PAINT, WM_SETFONT, WM_SETICON,
    WM_SIZE, WNDCLASSW, WS_CAPTION, WS_CHILD, WS_CLIPCHILDREN, WS_EX_CONTROLPARENT, WS_MINIMIZEBOX,
    WS_OVERLAPPED, WS_SYSMENU, WS_TABSTOP,
};

use crate::ime_switch::{decode_recorded_msg, set_shortcut_recorder, WM_APP_RECORDED_SHORTCUT};

use self::model::{
    compute_layout, dip_to_px, px_to_dip, window_client_size_px, FocusId, PrefsLayout, PrefsPage,
    PrefsState, MAX_EXPANSION_LEN, MAX_SHORTCUT_LEN, TABLE_ROW_H,
};
use crate::layout::RectF;
use crate::{Preferences, SaveOutcome, UiEvent};

const PREFS_CLASS: windows::core::PCWSTR = w!("HallelujahIME_Preferences");
const WM_MOUSELEAVE: u32 = 0x02A3;
const ID_FILTER: isize = 2001;
const ID_SHORTCUT: isize = 2002;
const ID_EXPANSION: isize = 2003;
const WINDOW_STYLE: u32 =
    WS_OVERLAPPED.0 | WS_CAPTION.0 | WS_SYSMENU.0 | WS_MINIMIZEBOX.0 | WS_CLIPCHILDREN.0;
const WINDOW_EX_STYLE: u32 = WS_EX_CONTROLPARENT.0;
const SUB_BORDER_COLOR: u32 = 0xDCE5E2;

static ORIG_EDIT_PROC: AtomicUsize = AtomicUsize::new(0);

struct State {
    hwnd: Cell<HWND>,
    events: Sender<UiEvent>,
    d2d_factory: ID2D1Factory,
    painter: paint::PrefsPainter,
    rt: RefCell<Option<ID2D1HwndRenderTarget>>,
    model: RefCell<PrefsState>,
    layout: RefCell<PrefsLayout>,
    dpi: Cell<u32>,
    show_focus_ring: Cell<bool>,
    tracking_leave: Cell<bool>,
    dragging_scroll: Cell<bool>,
    syncing_edits: Cell<bool>,
    edit_brush: HBRUSH,
    edit_font: Cell<HFONT>,
    filter_hwnd: Cell<HWND>,
    shortcut_hwnd: Cell<HWND>,
    expansion_hwnd: Cell<HWND>,
}

impl Drop for State {
    fn drop(&mut self) {
        let font = self.edit_font.replace(HFONT::default());
        unsafe {
            if !font.is_invalid() {
                let _ = DeleteObject(HGDIOBJ(font.0));
            }
            if !self.edit_brush.is_invalid() {
                let _ = DeleteObject(HGDIOBJ(self.edit_brush.0));
            }
        }
    }
}

pub(crate) struct SettingsDialog {
    hwnd: HWND,
    // Heap-pinned address referenced by GWLP_USERDATA; DestroyWindow runs before drop.
    state: Box<State>,
}

impl SettingsDialog {
    pub fn new(events: Sender<UiEvent>) -> WinResult<Self> {
        unsafe {
            let hinst = GetModuleHandleW(None)?;
            let wc = WNDCLASSW {
                style: CS_HREDRAW | CS_VREDRAW | CS_DBLCLKS,
                lpfnWndProc: Some(prefs_wnd_proc),
                hInstance: hinst.into(),
                lpszClassName: PREFS_CLASS,
                hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
                ..Default::default()
            };
            let _ = RegisterClassW(&wc);

            let d2d_factory: ID2D1Factory = D2D1CreateFactory(
                D2D1_FACTORY_TYPE_SINGLE_THREADED,
                Some(&D2D1_FACTORY_OPTIONS::default()),
            )?;
            let painter = paint::PrefsPainter::new()?;
            let edit_brush = CreateSolidBrush(COLORREF(0x00FF_FFFF));

            let state = Box::new(State {
                hwnd: Cell::new(HWND::default()),
                events,
                d2d_factory,
                painter,
                rt: RefCell::new(None),
                model: RefCell::new(PrefsState::default()),
                layout: RefCell::new(PrefsLayout::default()),
                dpi: Cell::new(96),
                show_focus_ring: Cell::new(false),
                tracking_leave: Cell::new(false),
                dragging_scroll: Cell::new(false),
                syncing_edits: Cell::new(false),
                edit_brush,
                edit_font: Cell::new(HFONT::default()),
                filter_hwnd: Cell::new(HWND::default()),
                shortcut_hwnd: Cell::new(HWND::default()),
                expansion_hwnd: Cell::new(HWND::default()),
            });

            let hwnd = CreateWindowExW(
                windows::Win32::UI::WindowsAndMessaging::WINDOW_EX_STYLE(WINDOW_EX_STYLE),
                PREFS_CLASS,
                w!("Hallelujah Preferences"),
                windows::Win32::UI::WindowsAndMessaging::WINDOW_STYLE(WINDOW_STYLE),
                0,
                0,
                720,
                520,
                None,
                None,
                hinst,
                Some(std::ptr::from_ref(&*state) as *const c_void),
            )?;
            // Wrap immediately so any subsequent `?` runs `Drop` and destroys `hwnd`
            // before `state` is freed (preventing dangling `GWLP_USERDATA`).
            let dialog = Self { hwnd, state };
            dialog.state.hwnd.set(hwnd);

            let dpi = GetDpiForWindow(hwnd).max(96);
            dialog.state.dpi.set(dpi);
            apply_dwm_style(hwnd);

            for (which, size) in [(ICON_SMALL, 16), (ICON_BIG, 32)] {
                let icon = crate::tray::app_icon(size);
                SendMessageW(
                    hwnd,
                    WM_SETICON,
                    WPARAM(which as usize),
                    LPARAM(icon.0 as isize),
                );
            }

            dialog.state.create_edit_controls(hwnd, hinst.into())?;
            dialog.state.update_edit_font(dpi);
            dialog.state.resize_for_dpi_and_center(dpi);
            dialog.state.recompute_layout_and_edits();

            Ok(dialog)
        }
    }

    pub fn show(&self, preferences: Preferences) {
        self.state.stop_recording();
        unsafe {
            if !IsWindowVisible(self.hwnd).as_bool() {
                self.state.model.borrow_mut().load_preferences(preferences);
                self.state.show_focus_ring.set(false);
                self.state.sync_edits_from_model();
                self.state.recompute_layout_and_edits();
                let dpi = GetDpiForWindow(self.hwnd).max(96);
                if dpi != self.state.dpi.get() {
                    self.state.dpi.set(dpi);
                    self.state.update_edit_font(dpi);
                    self.state.resize_for_dpi_and_center(dpi);
                    self.state.recompute_layout_and_edits();
                }
                let _ = ShowWindow(self.hwnd, SW_SHOW);
                self.state.repaint_now();
            } else if IsIconic(self.hwnd).as_bool() {
                let _ = ShowWindow(self.hwnd, SW_RESTORE);
            }
            let _ = SetForegroundWindow(self.hwnd);
        }
    }

    pub fn apply_save_outcome(&self, outcome: SaveOutcome) {
        self.state.stop_recording();
        let should_hide = self.state.model.borrow_mut().apply_save_outcome(outcome);
        if should_hide {
            self.state.sync_edits_from_model();
            unsafe {
                let _ = ShowWindow(self.hwnd, SW_HIDE);
            }
        } else {
            self.state.recompute_layout_and_edits();
            self.state.repaint_now();
        }
    }

    pub fn set_annotations(&self, enabled: bool) {
        self.state
            .model
            .borrow_mut()
            .apply_external_annotations(enabled);
        unsafe {
            if IsWindowVisible(self.hwnd).as_bool() {
                self.state.repaint_now();
            }
        }
    }

    pub fn show_banner_error(&self, message: &str) {
        self.state.model.borrow_mut().show_error_banner(message);
        self.state.recompute_layout_and_edits();
        unsafe {
            if IsWindowVisible(self.hwnd).as_bool() {
                self.state.repaint_now();
            }
        }
    }

    pub fn handle_message(&self, msg: &MSG) -> bool {
        unsafe {
            if !IsWindowVisible(self.hwnd).as_bool() {
                return false;
            }
            let focused = GetFocus();
            let belongs = focused == self.hwnd
                || focused == self.state.filter_hwnd.get()
                || focused == self.state.shortcut_hwnd.get()
                || focused == self.state.expansion_hwnd.get();
            if !belongs {
                return false;
            }

            if msg.message == WM_KEYDOWN {
                if self.state.model.borrow().recording_shortcut {
                    return false;
                }
                let vk = msg.wParam.0 as u16;
                if vk == VK_TAB.0 {
                    let shift = (GetKeyState(VK_SHIFT.0 as i32) as u16 & 0x8000) != 0;
                    self.state.handle_tab(shift);
                    return true;
                }
                if vk == VK_ESCAPE.0 {
                    self.state.handle_escape();
                    return true;
                }
            }
            false
        }
    }
}

impl Drop for SettingsDialog {
    fn drop(&mut self) {
        self.state.stop_recording();
        self.state.rt.replace(None);
        unsafe {
            let _ = DestroyWindow(self.hwnd);
        }
    }
}

impl State {
    unsafe fn create_edit_controls(
        &self,
        parent: HWND,
        hinst: windows::Win32::Foundation::HINSTANCE,
    ) -> WinResult<()> {
        let specs = [
            (ID_FILTER, 128usize, w!("Filter"), &self.filter_hwnd),
            (
                ID_SHORTCUT,
                MAX_SHORTCUT_LEN,
                w!("Shortcut"),
                &self.shortcut_hwnd,
            ),
            (
                ID_EXPANSION,
                MAX_EXPANSION_LEN,
                w!("Expansion"),
                &self.expansion_hwnd,
            ),
        ];
        for (id, limit, cue, slot) in specs {
            let child = CreateWindowExW(
                windows::Win32::UI::WindowsAndMessaging::WINDOW_EX_STYLE(0),
                w!("EDIT"),
                w!(""),
                windows::Win32::UI::WindowsAndMessaging::WINDOW_STYLE(
                    WS_CHILD.0 | WS_TABSTOP.0 | ES_AUTOHSCROLL as u32,
                ),
                0,
                0,
                10,
                10,
                parent,
                HMENU(id as *mut c_void),
                hinst,
                None,
            )?;
            SendMessageW(child, EM_LIMITTEXT, WPARAM(limit), LPARAM(0));
            SendMessageW(
                child,
                EM_SETCUEBANNER,
                WPARAM(1),
                LPARAM(cue.as_ptr() as isize),
            );
            SetWindowLongPtrW(child, GWLP_USERDATA, std::ptr::from_ref(self) as isize);
            let prev = SetWindowLongPtrW(
                child,
                GWLP_WNDPROC,
                edit_subclass_proc as *const () as isize,
            );
            let _ = ORIG_EDIT_PROC.compare_exchange(
                0,
                prev as usize,
                Ordering::AcqRel,
                Ordering::Acquire,
            );
            slot.set(child);
        }
        Ok(())
    }

    fn update_edit_font(&self, dpi: u32) {
        let height = -((13.0 * dpi.max(72) as f32 / 96.0).round() as i32);
        unsafe {
            let font = CreateFontW(
                height,
                0,
                0,
                0,
                400,
                0,
                0,
                0,
                1,
                0,
                0,
                CLEARTYPE_QUALITY.0 as u32,
                0,
                w!("Segoe UI"),
            );
            if !font.is_invalid() {
                for hwnd in [
                    self.filter_hwnd.get(),
                    self.shortcut_hwnd.get(),
                    self.expansion_hwnd.get(),
                ] {
                    if !hwnd.is_invalid() {
                        SendMessageW(hwnd, WM_SETFONT, WPARAM(font.0 as usize), LPARAM(1));
                    }
                }
                let old = self.edit_font.replace(font);
                if !old.is_invalid() {
                    let _ = DeleteObject(HGDIOBJ(old.0));
                }
            }
        }
    }

    fn resize_for_dpi_and_center(&self, dpi: u32) {
        let (cw, ch) = window_client_size_px(dpi);
        let mut wr = RECT {
            left: 0,
            top: 0,
            right: cw,
            bottom: ch,
        };
        unsafe {
            let _ = AdjustWindowRectExForDpi(
                &mut wr,
                windows::Win32::UI::WindowsAndMessaging::WINDOW_STYLE(WINDOW_STYLE),
                false,
                windows::Win32::UI::WindowsAndMessaging::WINDOW_EX_STYLE(WINDOW_EX_STYLE),
                dpi,
            );
            let ow = wr.right - wr.left;
            let oh = wr.bottom - wr.top;
            let mut info = MONITORINFO {
                cbSize: core::mem::size_of::<MONITORINFO>() as u32,
                ..Default::default()
            };
            let hmon = MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTONEAREST);
            let (x, y) = if GetMonitorInfoW(hmon, &mut info).as_bool() {
                let mw = info.rcWork.right - info.rcWork.left;
                let mh = info.rcWork.bottom - info.rcWork.top;
                (
                    info.rcWork.left + (mw - ow) / 2,
                    info.rcWork.top + (mh - oh) / 2,
                )
            } else {
                (200, 140)
            };
            let _ = SetWindowPos(
                self.hwnd.get(),
                None,
                x,
                y,
                ow,
                oh,
                SWP_NOZORDER | SWP_NOACTIVATE,
            );
        }
    }

    fn client_size_dip(&self) -> (f32, f32) {
        let mut rc = RECT::default();
        let dpi = self.dpi.get().max(72);
        unsafe {
            let _ = GetClientRect(self.hwnd.get(), &mut rc);
        }
        let w = px_to_dip((rc.right - rc.left).max(1), dpi);
        let h = px_to_dip((rc.bottom - rc.top).max(1), dpi);
        (w, h)
    }

    fn recompute_layout_and_edits(&self) {
        let (w, h) = self.client_size_dip();
        let layout = compute_layout(&mut self.model.borrow_mut(), w, h);
        let show_edits = self.model.borrow().page == PrefsPage::Substitutions;
        let dpi = self.dpi.get().max(72);

        let pairs = [
            (self.filter_hwnd.get(), layout.filter_edit_rect),
            (self.shortcut_hwnd.get(), layout.shortcut_edit_rect),
            (self.expansion_hwnd.get(), layout.expansion_edit_rect),
        ];
        // Commit the new layout before ShowWindow/MoveWindow because hiding a focused EDIT
        // fires EN_KILLFOCUS synchronously and triggers an immediate repaint.
        self.layout.replace(layout);
        unsafe {
            for (child, maybe_r) in pairs {
                if child.is_invalid() {
                    continue;
                }
                if show_edits {
                    if let Some(r) = maybe_r {
                        // Vertically center single-line EDIT text cleanly inside the 32 DIP D2D frame.
                        let edit_h_dip = 19.0_f32;
                        let x = dip_to_px(r.x + 8.0, dpi);
                        let y = dip_to_px(r.y + (r.height - edit_h_dip) * 0.5, dpi);
                        let ew = dip_to_px((r.width - 14.0).max(12.0), dpi);
                        let eh = dip_to_px(edit_h_dip, dpi);
                        let _ = MoveWindow(child, x, y, ew, eh, true);
                        let _ = ShowWindow(child, SW_SHOW);
                    }
                } else {
                    let _ = ShowWindow(child, SW_HIDE);
                }
            }
        }
    }

    fn sync_edits_from_model(&self) {
        self.syncing_edits.set(true);
        let (filter, shortcut, expansion) = {
            let m = self.model.borrow();
            (
                m.filter_text.clone(),
                m.shortcut_text.clone(),
                m.expansion_text.clone(),
            )
        };
        unsafe {
            let _ = SetWindowTextW(self.filter_hwnd.get(), &HSTRING::from(filter));
            let _ = SetWindowTextW(self.shortcut_hwnd.get(), &HSTRING::from(shortcut));
            let _ = SetWindowTextW(self.expansion_hwnd.get(), &HSTRING::from(expansion));
        }
        self.syncing_edits.set(false);
    }

    fn read_edit_text(hwnd: HWND) -> String {
        unsafe {
            let len = GetWindowTextLengthW(hwnd);
            if len <= 0 {
                return String::new();
            }
            let mut buf = vec![0u16; len as usize + 1];
            let got = GetWindowTextW(hwnd, &mut buf) as usize;
            String::from_utf16_lossy(&buf[..got])
        }
    }

    fn on_edit_change(&self, id: isize) {
        if self.syncing_edits.get() {
            return;
        }
        {
            let mut m = self.model.borrow_mut();
            match id {
                ID_FILTER => {
                    m.filter_text = Self::read_edit_text(self.filter_hwnd.get());
                    m.scroll_offset_dip = 0.0;
                }
                ID_SHORTCUT => {
                    m.shortcut_text = Self::read_edit_text(self.shortcut_hwnd.get());
                    m.validation_error = None;
                }
                ID_EXPANSION => {
                    m.expansion_text = Self::read_edit_text(self.expansion_hwnd.get());
                    m.validation_error = None;
                }
                _ => return,
            }
        }
        self.recompute_layout_and_edits();
        self.repaint_now();
    }

    fn submit_substitution(&self) {
        let ok = self.model.borrow_mut().validate_and_submit_substitution();
        if ok {
            self.sync_edits_from_model();
            unsafe {
                let _ = SetFocus(self.shortcut_hwnd.get());
            }
        }
        self.recompute_layout_and_edits();
        self.repaint_now();
    }

    fn start_recording(&self) {
        self.model.borrow_mut().recording_shortcut = true;
        set_shortcut_recorder(Some(self.hwnd.get()));
    }

    fn stop_recording(&self) {
        let was_recording = {
            let mut m = self.model.borrow_mut();
            let prev = m.recording_shortcut;
            m.recording_shortcut = false;
            prev
        };
        if was_recording {
            set_shortcut_recorder(None);
        }
    }

    fn on_recorded_shortcut(&self, wp: WPARAM, lp: LPARAM) {
        self.stop_recording();
        if let Some(shortcut) = decode_recorded_msg(wp.0, lp.0) {
            self.model.borrow_mut().draft_config.switch_shortcut = shortcut;
        }
        self.repaint_now();
    }

    fn trigger_save(&self) {
        self.stop_recording();
        let pending = self.model.borrow_mut().prepare_save();
        self.recompute_layout_and_edits();
        self.repaint_now();
        if let Some((preferences, original)) = pending {
            let _ = self.events.send(UiEvent::SaveSettings {
                preferences,
                original,
            });
        }
    }

    fn handle_escape(&self) {
        if self.model.borrow().recording_shortcut {
            self.stop_recording();
            self.repaint_now();
            return;
        }
        let should_hide = self.model.borrow_mut().handle_escape();
        if should_hide {
            unsafe {
                let _ = ShowWindow(self.hwnd.get(), SW_HIDE);
            }
        } else {
            self.sync_edits_from_model();
            self.recompute_layout_and_edits();
            self.repaint_now();
        }
    }

    fn handle_tab(&self, backwards: bool) {
        self.show_focus_ring.set(true);
        let next = {
            let layout = self.layout.borrow();
            self.model.borrow_mut().step_focus(&layout, backwards)
        };
        unsafe {
            match next {
                FocusId::FilterEdit => {
                    let _ = SetFocus(self.filter_hwnd.get());
                }
                FocusId::ShortcutEdit => {
                    let _ = SetFocus(self.shortcut_hwnd.get());
                }
                FocusId::ExpansionEdit => {
                    let _ = SetFocus(self.expansion_hwnd.get());
                }
                _ => {
                    let _ = SetFocus(self.hwnd.get());
                }
            }
        }
        self.repaint_now();
    }

    fn activate_id(&self, id: FocusId) {
        if id != FocusId::SwitchShortcut {
            self.stop_recording();
        }
        match id {
            FocusId::NavAppearance => {
                self.model.borrow_mut().set_page(PrefsPage::Appearance);
                self.recompute_layout_and_edits();
            }
            FocusId::NavTyping => {
                self.model.borrow_mut().set_page(PrefsPage::Typing);
                self.recompute_layout_and_edits();
            }
            FocusId::NavSubstitutions => {
                self.model.borrow_mut().set_page(PrefsPage::Substitutions);
                self.recompute_layout_and_edits();
            }
            FocusId::LayoutVertical => {
                self.model.borrow_mut().draft_config.vertical = true;
                self.recompute_layout_and_edits();
            }
            FocusId::LayoutHorizontal => {
                self.model.borrow_mut().draft_config.vertical = false;
                self.recompute_layout_and_edits();
            }
            FocusId::GridCol(c) => {
                self.model.borrow_mut().draft_config.grid_columns = c.clamp(5, 9);
            }
            FocusId::ToggleAnnotations => {
                let mut m = self.model.borrow_mut();
                m.draft_config.show_annotation = !m.draft_config.show_annotation;
            }
            FocusId::ToggleHighlight => {
                let mut m = self.model.borrow_mut();
                m.draft_config.highlight_completion = !m.draft_config.highlight_completion;
            }
            FocusId::ToggleSpace => {
                let mut m = self.model.borrow_mut();
                m.draft_config.commit_word_with_space = !m.draft_config.commit_word_with_space;
            }
            FocusId::TogglePinyin => {
                let mut m = self.model.borrow_mut();
                m.draft_config.pinyin = !m.draft_config.pinyin;
                drop(m);
                self.recompute_layout_and_edits();
            }
            FocusId::RawPos(p) => {
                let mut m = self.model.borrow_mut();
                if m.draft_config.pinyin {
                    m.draft_config.raw_position = p.clamp(1, 9);
                }
            }
            FocusId::SwitchShortcut => {
                let is_rec = self.model.borrow().recording_shortcut;
                if is_rec {
                    self.stop_recording();
                } else {
                    self.start_recording();
                }
            }
            FocusId::SwitchShortcutClear => {
                self.stop_recording();
                self.model.borrow_mut().draft_config.switch_shortcut =
                    hallelujah_protocol::SwitchShortcut::Disabled;
            }
            FocusId::SubSubmit => {
                self.submit_substitution();
                return;
            }
            FocusId::SubCancelEdit => {
                if self.model.borrow_mut().cancel_edit_row() {
                    self.sync_edits_from_model();
                    self.recompute_layout_and_edits();
                }
            }
            FocusId::RowEdit(idx) => {
                if self.model.borrow_mut().begin_edit_by_index(idx) {
                    self.sync_edits_from_model();
                    self.recompute_layout_and_edits();
                    unsafe {
                        let _ = SetFocus(self.shortcut_hwnd.get());
                    }
                }
            }
            FocusId::RowDelete(idx) => {
                let edited_cleared = {
                    let mut m = self.model.borrow_mut();
                    let was_editing = m.editing_key.is_some();
                    m.delete_by_index(idx);
                    was_editing && m.editing_key.is_none()
                };
                if edited_cleared {
                    self.sync_edits_from_model();
                }
                self.recompute_layout_and_edits();
            }
            FocusId::BannerRetry | FocusId::Save => {
                self.trigger_save();
                return;
            }
            FocusId::Cancel => {
                unsafe {
                    let _ = ShowWindow(self.hwnd.get(), SW_HIDE);
                }
                return;
            }
            FocusId::FilterEdit | FocusId::ShortcutEdit | FocusId::ExpansionEdit => {}
        }
        self.repaint_now();
    }

    fn on_keydown(&self, vk: u16) {
        self.show_focus_ring.set(true);
        let focused = self.model.borrow().focused;
        match vk {
            x if x == VK_RETURN.0 || x == VK_SPACE.0 => {
                if let Some(id) = focused {
                    self.activate_id(id);
                } else if x == VK_RETURN.0 {
                    self.trigger_save();
                }
            }
            x if x == VK_LEFT.0 || x == VK_RIGHT.0 => {
                let delta: isize = if x == VK_RIGHT.0 { 1 } else { -1 };
                let mut m = self.model.borrow_mut();
                match focused {
                    Some(FocusId::GridCol(c)) => {
                        let nc = (c as isize + delta).clamp(5, 9) as usize;
                        m.draft_config.grid_columns = nc;
                        m.focused = Some(FocusId::GridCol(nc));
                    }
                    Some(FocusId::RawPos(p)) if m.draft_config.pinyin => {
                        let np = (p as isize + delta).clamp(1, 9) as usize;
                        m.draft_config.raw_position = np;
                        m.focused = Some(FocusId::RawPos(np));
                    }
                    Some(FocusId::LayoutVertical | FocusId::LayoutHorizontal) => {
                        m.draft_config.vertical = !m.draft_config.vertical;
                        m.focused = Some(if m.draft_config.vertical {
                            FocusId::LayoutVertical
                        } else {
                            FocusId::LayoutHorizontal
                        });
                        drop(m);
                        self.recompute_layout_and_edits();
                    }
                    _ => {}
                }
                self.repaint_now();
            }
            x if x == VK_UP.0 || x == VK_DOWN.0 => {
                let delta: isize = if x == VK_DOWN.0 { 1 } else { -1 };
                let mut m = self.model.borrow_mut();
                if matches!(
                    focused,
                    Some(FocusId::NavAppearance | FocusId::NavTyping | FocusId::NavSubstitutions)
                ) {
                    let cur = match m.page {
                        PrefsPage::Appearance => 0isize,
                        PrefsPage::Typing => 1,
                        PrefsPage::Substitutions => 2,
                    };
                    let next = (cur + delta).clamp(0, 2);
                    let (page, fid) = match next {
                        0 => (PrefsPage::Appearance, FocusId::NavAppearance),
                        1 => (PrefsPage::Typing, FocusId::NavTyping),
                        _ => (PrefsPage::Substitutions, FocusId::NavSubstitutions),
                    };
                    m.set_page(page);
                    m.focused = Some(fid);
                    drop(m);
                    self.recompute_layout_and_edits();
                    self.repaint_now();
                }
            }
            _ => {}
        }
    }

    fn pointer_dip(&self, lp: LPARAM) -> (f32, f32) {
        let dpi = self.dpi.get().max(72);
        let x = (lp.0 & 0xFFFF) as i16 as i32;
        let y = ((lp.0 >> 16) & 0xFFFF) as i16 as i32;
        (px_to_dip(x, dpi), px_to_dip(y, dpi))
    }

    fn scroll_from_thumb_y(&self, y_dip: f32) {
        let (track, body_h) = {
            let l = self.layout.borrow();
            (
                l.scrollbar_track,
                l.table_body.map(|b| b.height).unwrap_or(0.0),
            )
        };
        let Some(track) = track else {
            return;
        };
        let total = self.model.borrow().filtered_indices().len() as f32 * TABLE_ROW_H;
        let max_scroll = (total - body_h).max(0.0);
        if max_scroll <= 0.0 || track.height <= 1.0 {
            return;
        }
        let frac = ((y_dip - track.y) / track.height).clamp(0.0, 1.0);
        self.model.borrow_mut().scroll_offset_dip = frac * max_scroll;
        self.recompute_layout_and_edits();
        self.repaint_now();
    }

    fn on_mouse_move(&self, lp: LPARAM) {
        if !self.tracking_leave.get() {
            let mut tme = TRACKMOUSEEVENT {
                cbSize: core::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                dwFlags: TME_LEAVE,
                hwndTrack: self.hwnd.get(),
                dwHoverTime: 0,
            };
            unsafe {
                if TrackMouseEvent(&mut tme).is_ok() {
                    self.tracking_leave.set(true);
                }
            }
        }
        let (x, y) = self.pointer_dip(lp);
        if self.dragging_scroll.get() {
            self.scroll_from_thumb_y(y);
            return;
        }
        let hit = self.layout.borrow().hit_test(x, y);
        let is_edit = matches!(
            hit,
            Some(FocusId::FilterEdit | FocusId::ShortcutEdit | FocusId::ExpansionEdit)
        );
        let hover_target = if is_edit { None } else { hit };
        let prev = self.model.borrow().hovered;
        if hover_target != prev {
            self.model.borrow_mut().hovered = hover_target;
            self.repaint_now();
        }
        unsafe {
            let cursor_id = if is_edit {
                IDC_IBEAM
            } else if hit.is_some() {
                IDC_HAND
            } else {
                IDC_ARROW
            };
            if let Ok(cur) = LoadCursorW(None, cursor_id) {
                SetCursor(cur);
            }
        }
    }

    fn on_mouse_leave(&self) {
        self.tracking_leave.set(false);
        if self.model.borrow_mut().hovered.take().is_some() {
            self.repaint_now();
        }
    }

    fn on_lbutton_down(&self, lp: LPARAM) {
        self.show_focus_ring.set(false);
        let (x, y) = self.pointer_dip(lp);
        let (track, hit, row_hit) = {
            let l = self.layout.borrow();
            (
                l.scrollbar_track,
                l.hit_test(x, y),
                l.hit_test_table_row(x, y),
            )
        };
        if hit != Some(FocusId::SwitchShortcut) && self.model.borrow().recording_shortcut {
            self.stop_recording();
            self.repaint_now();
        }
        if let Some(tr) = track {
            if RectF::new(tr.x - 4.0, tr.y, tr.width + 8.0, tr.height).contains(x, y) {
                self.dragging_scroll.set(true);
                unsafe {
                    SetCapture(self.hwnd.get());
                }
                self.scroll_from_thumb_y(y);
                return;
            }
        }
        if let Some(id) = hit {
            self.model.borrow_mut().focused = Some(id);
            unsafe {
                let target = match id {
                    FocusId::FilterEdit => self.filter_hwnd.get(),
                    FocusId::ShortcutEdit => self.shortcut_hwnd.get(),
                    FocusId::ExpansionEdit => self.expansion_hwnd.get(),
                    _ => self.hwnd.get(),
                };
                let _ = SetFocus(target);
            }
            if matches!(
                id,
                FocusId::FilterEdit | FocusId::ShortcutEdit | FocusId::ExpansionEdit
            ) {
                self.repaint_now();
            } else {
                self.activate_id(id);
            }
            return;
        }
        if let Some(data_idx) = row_hit {
            let key = self
                .model
                .borrow()
                .draft_substitutions
                .get(data_idx)
                .map(|(k, _)| k.clone());
            self.model.borrow_mut().selected_key = key;
            self.repaint_now();
        }
    }

    fn on_lbutton_dblclk(&self, lp: LPARAM) {
        let (x, y) = self.pointer_dip(lp);
        if self.layout.borrow().hit_test(x, y).is_some() {
            // Preserve rapid clicks on Delete/toggles/buttons instead of treating them as row edits.
            self.on_lbutton_down(lp);
            return;
        }
        if let Some(data_idx) = self.layout.borrow().hit_test_table_row(x, y) {
            if self.model.borrow_mut().begin_edit_by_index(data_idx) {
                self.sync_edits_from_model();
                self.recompute_layout_and_edits();
                unsafe {
                    let _ = SetFocus(self.shortcut_hwnd.get());
                }
                self.repaint_now();
            }
        }
    }

    fn on_mouse_wheel(&self, wp: WPARAM) {
        if self.model.borrow().page != PrefsPage::Substitutions {
            return;
        }
        let delta = ((wp.0 >> 16) as u16) as i16 as f32;
        let body_h = self
            .layout
            .borrow()
            .table_body
            .map(|b| b.height)
            .unwrap_or(0.0);
        self.model
            .borrow_mut()
            .scroll_by(-delta / 120.0 * TABLE_ROW_H * 2.0, body_h);
        self.recompute_layout_and_edits();
        self.repaint_now();
    }

    fn ensure_rt(&self, px_w: u32, px_h: u32) -> WinResult<ID2D1HwndRenderTarget> {
        if let Some(rt) = self.rt.borrow().as_ref() {
            return Ok(rt.clone());
        }
        let dpi = self.dpi.get().max(72) as f32;
        let rt_props = D2D1_RENDER_TARGET_PROPERTIES {
            r#type: D2D1_RENDER_TARGET_TYPE_DEFAULT,
            pixelFormat: D2D1_PIXEL_FORMAT {
                format: DXGI_FORMAT_B8G8R8A8_UNORM,
                alphaMode: D2D1_ALPHA_MODE_IGNORE,
            },
            dpiX: dpi,
            dpiY: dpi,
            usage: D2D1_RENDER_TARGET_USAGE_NONE,
            minLevel: D2D1_FEATURE_LEVEL_DEFAULT,
        };
        let hwnd_props = D2D1_HWND_RENDER_TARGET_PROPERTIES {
            hwnd: self.hwnd.get(),
            pixelSize: D2D_SIZE_U {
                width: px_w.max(1),
                height: px_h.max(1),
            },
            presentOptions: D2D1_PRESENT_OPTIONS_NONE,
        };
        let rt = unsafe {
            let rt = self
                .d2d_factory
                .CreateHwndRenderTarget(&rt_props, &hwnd_props)?;
            rt.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_CLEARTYPE);
            rt
        };
        self.rt.replace(Some(rt.clone()));
        Ok(rt)
    }

    fn paint(&self) {
        let mut ps = PAINTSTRUCT::default();
        let mut rc = RECT::default();
        unsafe {
            let _ = BeginPaint(self.hwnd.get(), &mut ps);
            let _ = GetClientRect(self.hwnd.get(), &mut rc);
            let pw = (rc.right - rc.left).max(1) as u32;
            let ph = (rc.bottom - rc.top).max(1) as u32;
            let dpi = self.dpi.get().max(72) as f32;

            for attempt in 0..2 {
                let Ok(rt) = self.ensure_rt(pw, ph) else {
                    break;
                };
                if attempt == 0 {
                    let _ = rt.Resize(&D2D_SIZE_U {
                        width: pw,
                        height: ph,
                    });
                    rt.SetDpi(dpi, dpi);
                }
                let Ok(base): WinResult<ID2D1RenderTarget> = rt.cast() else {
                    break;
                };
                let model = self.model.borrow();
                let layout = self.layout.borrow();
                match self
                    .painter
                    .render(&base, &model, &layout, self.show_focus_ring.get(), false)
                {
                    Ok(()) => break,
                    Err(e) if e.code() == D2DERR_RECREATE_TARGET && attempt == 0 => {
                        drop(base);
                        self.rt.replace(None);
                    }
                    Err(_) => break,
                }
            }
            let _ = EndPaint(self.hwnd.get(), &ps);
        }
    }

    fn repaint_now(&self) {
        unsafe {
            let _ = InvalidateRect(self.hwnd.get(), None, false);
            let _ = UpdateWindow(self.hwnd.get());
        }
    }
}

fn apply_dwm_style(hwnd: HWND) {
    let pref: DWM_WINDOW_CORNER_PREFERENCE = DWMWCP_ROUND;
    let border: u32 = crate::renderer::rgb_to_colorref(SUB_BORDER_COLOR);
    unsafe {
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_WINDOW_CORNER_PREFERENCE,
            &pref as *const _ as *const c_void,
            core::mem::size_of::<DWM_WINDOW_CORNER_PREFERENCE>() as u32,
        );
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_BORDER_COLOR,
            &border as *const _ as *const c_void,
            core::mem::size_of::<u32>() as u32,
        );
    }
}

unsafe extern "system" fn edit_subclass_proc(
    hwnd: HWND,
    msg: u32,
    wp: WPARAM,
    lp: LPARAM,
) -> LRESULT {
    let state = (GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const State).as_ref();
    if let Some(state) = state {
        match msg {
            WM_KEYDOWN => {
                let vk = wp.0 as u16;
                if vk == VK_RETURN.0 {
                    if hwnd == state.shortcut_hwnd.get() || hwnd == state.expansion_hwnd.get() {
                        state.submit_substitution();
                    }
                    return LRESULT(0);
                }
                if vk == VK_ESCAPE.0 {
                    state.handle_escape();
                    return LRESULT(0);
                }
                if vk == VK_TAB.0 {
                    let shift = (GetKeyState(VK_SHIFT.0 as i32) as u16 & 0x8000) != 0;
                    state.handle_tab(shift);
                    return LRESULT(0);
                }
            }
            WM_CHAR => {
                // Suppress Windows system beep for Enter/Esc/Tab handled on WM_KEYDOWN.
                if matches!(wp.0 as u32, 0x09 | 0x0D | 0x1B) {
                    return LRESULT(0);
                }
            }
            WM_NCDESTROY => {
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
            }
            _ => {}
        }
    }
    let orig = ORIG_EDIT_PROC.load(Ordering::Acquire);
    if orig != 0 {
        let proc_fn: windows::Win32::UI::WindowsAndMessaging::WNDPROC = core::mem::transmute(orig);
        CallWindowProcW(proc_fn, hwnd, msg, wp, lp)
    } else {
        DefWindowProcW(hwnd, msg, wp, lp)
    }
}

unsafe extern "system" fn prefs_wnd_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if msg == windows::Win32::UI::WindowsAndMessaging::WM_NCCREATE {
        let cs = lp.0 as *const windows::Win32::UI::WindowsAndMessaging::CREATESTRUCTW;
        if let Some(cs) = cs.as_ref() {
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, cs.lpCreateParams as isize);
            if let Some(state) = (cs.lpCreateParams as *const State).as_ref() {
                state.hwnd.set(hwnd);
            }
        }
        return DefWindowProcW(hwnd, msg, wp, lp);
    }
    if msg == WM_NCDESTROY {
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
        return DefWindowProcW(hwnd, msg, wp, lp);
    }
    let Some(state) = (GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const State).as_ref() else {
        return DefWindowProcW(hwnd, msg, wp, lp);
    };
    match msg {
        WM_ERASEBKGND => LRESULT(1),
        WM_PAINT => {
            state.paint();
            LRESULT(0)
        }
        WM_SIZE => {
            state.recompute_layout_and_edits();
            LRESULT(0)
        }
        WM_CTLCOLOREDIT => {
            let dc = HDC(wp.0 as _);
            SetBkColor(dc, COLORREF(0x00FF_FFFF));
            SetTextColor(dc, COLORREF(crate::renderer::rgb_to_colorref(0x182622)));
            LRESULT(state.edit_brush.0 as isize)
        }
        WM_COMMAND => {
            let id = (wp.0 & 0xFFFF) as isize;
            let code = (wp.0 >> 16) as u32;
            match code {
                EN_CHANGE => state.on_edit_change(id),
                EN_SETFOCUS => {
                    let fid = match id {
                        ID_FILTER => FocusId::FilterEdit,
                        ID_SHORTCUT => FocusId::ShortcutEdit,
                        ID_EXPANSION => FocusId::ExpansionEdit,
                        _ => return LRESULT(0),
                    };
                    state.model.borrow_mut().focused = Some(fid);
                    state.repaint_now();
                }
                EN_KILLFOCUS => state.repaint_now(),
                _ => {}
            }
            LRESULT(0)
        }
        WM_MOUSEMOVE => {
            state.on_mouse_move(lp);
            LRESULT(0)
        }
        WM_MOUSELEAVE => {
            state.on_mouse_leave();
            LRESULT(0)
        }
        WM_LBUTTONDOWN => {
            state.on_lbutton_down(lp);
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            if state.dragging_scroll.replace(false) {
                let _ = ReleaseCapture();
            }
            LRESULT(0)
        }
        WM_CAPTURECHANGED => {
            state.dragging_scroll.set(false);
            LRESULT(0)
        }
        WM_LBUTTONDBLCLK => {
            state.on_lbutton_dblclk(lp);
            LRESULT(0)
        }
        WM_MOUSEWHEEL => {
            state.on_mouse_wheel(wp);
            LRESULT(0)
        }
        WM_KEYDOWN => {
            if !state.model.borrow().recording_shortcut {
                state.on_keydown(wp.0 as u16);
            }
            LRESULT(0)
        }
        WM_APP_RECORDED_SHORTCUT => {
            state.on_recorded_shortcut(wp, lp);
            LRESULT(0)
        }
        WM_ACTIVATE => {
            if (wp.0 & 0xFFFF) == 0 && state.model.borrow().recording_shortcut {
                state.stop_recording();
                state.repaint_now();
            }
            DefWindowProcW(hwnd, msg, wp, lp)
        }
        WM_DPICHANGED => {
            let new_dpi = (wp.0 & 0xFFFF) as u32;
            if new_dpi >= 72 {
                state.dpi.set(new_dpi);
                state.update_edit_font(new_dpi);
                if let Some(rect) = (lp.0 as *const RECT).as_ref() {
                    let _ = SetWindowPos(
                        hwnd,
                        None,
                        rect.left,
                        rect.top,
                        rect.right - rect.left,
                        rect.bottom - rect.top,
                        SWP_NOZORDER | SWP_NOACTIVATE,
                    );
                }
                state.recompute_layout_and_edits();
                state.repaint_now();
            }
            LRESULT(0)
        }
        WM_CLOSE => {
            state.stop_recording();
            let _ = ShowWindow(hwnd, SW_HIDE);
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wp, lp),
    }
}

/// Render a Plan A Preferences state offscreen via the real Direct2D/DirectWrite painter
/// into a top-down BGRA byte buffer (`width * height * 4`).
pub fn capture_prefs_view_bgra(state: &mut PrefsState, dpi: u32) -> WinResult<(u32, u32, Vec<u8>)> {
    let dpi = dpi.max(72);
    let (cw, ch) = window_client_size_px(dpi);
    let w = cw.max(1) as u32;
    let h = ch.max(1) as u32;

    let d2d_factory: ID2D1Factory = unsafe {
        D2D1CreateFactory(
            D2D1_FACTORY_TYPE_SINGLE_THREADED,
            Some(&D2D1_FACTORY_OPTIONS::default()),
        )?
    };
    let painter = paint::PrefsPainter::new()?;
    let layout = compute_layout(state, model::WIN_W_DIP, model::WIN_H_DIP);

    let bmi = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: core::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: w as i32,
            biHeight: -(h as i32), // top-down
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };

    unsafe {
        let mem_dc = CreateCompatibleDC(None);
        if mem_dc.is_invalid() {
            return Err(windows::core::Error::from_win32());
        }
        let mut bits: *mut c_void = core::ptr::null_mut();
        let dib = CreateDIBSection(mem_dc, &bmi, DIB_RGB_COLORS, &mut bits, None, 0);
        let Ok(dib) = dib else {
            let _ = DeleteDC(mem_dc);
            return Err(windows::core::Error::from_win32());
        };
        let old_obj = SelectObject(mem_dc, HGDIOBJ(dib.0));

        let rt_props = D2D1_RENDER_TARGET_PROPERTIES {
            r#type: D2D1_RENDER_TARGET_TYPE_DEFAULT,
            pixelFormat: D2D1_PIXEL_FORMAT {
                format: DXGI_FORMAT_B8G8R8A8_UNORM,
                alphaMode: D2D1_ALPHA_MODE_IGNORE,
            },
            dpiX: dpi as f32,
            dpiY: dpi as f32,
            usage: D2D1_RENDER_TARGET_USAGE_NONE,
            minLevel: D2D1_FEATURE_LEVEL_DEFAULT,
        };
        let rc = RECT {
            left: 0,
            top: 0,
            right: w as i32,
            bottom: h as i32,
        };

        let result = (|| -> WinResult<Vec<u8>> {
            let dc_rt: ID2D1DCRenderTarget = d2d_factory.CreateDCRenderTarget(&rt_props)?;
            dc_rt.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_CLEARTYPE);
            dc_rt.BindDC(mem_dc, &rc)?;
            dc_rt.SetDpi(dpi as f32, dpi as f32);
            let base: ID2D1RenderTarget = dc_rt.cast()?;
            painter.render(&base, state, &layout, false, true)?;
            let slice = core::slice::from_raw_parts(bits as *const u8, (w * h * 4) as usize);
            Ok(slice.to_vec())
        })();

        let _ = SelectObject(mem_dc, old_obj);
        let _ = DeleteObject(HGDIOBJ(dib.0));
        let _ = DeleteDC(mem_dc);

        result.map(|buf| (w, h, buf))
    }
}
