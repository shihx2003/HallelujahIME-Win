//! Dedicated Win32 UI thread owning the non-activating candidate popup window and message loop.

use std::ffi::c_void;
use std::sync::{mpsc, Arc};
use std::thread;

use hallelujah_protocol::{CaretRect, PanelSnapshot};
use windows::core::w;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::Graphics::Dwm::{
    DwmSetWindowAttribute, DWMWA_BORDER_COLOR, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND,
    DWM_WINDOW_CORNER_PREFERENCE,
};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, EndPaint, GetMonitorInfoW, InvalidateRect, MonitorFromPoint, UpdateWindow,
    MONITORINFO, MONITOR_DEFAULTTONEAREST, PAINTSTRUCT,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::{
    GetDpiForWindow, SetThreadDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{TrackMouseEvent, TME_LEAVE, TRACKMOUSEEVENT};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetClientRect, GetCursorPos,
    GetMessageW, GetWindowLongPtrW, PostQuitMessage, RegisterClassW, RegisterWindowMessageW,
    SetWindowLongPtrW, SetWindowPos, ShowWindow, TranslateMessage, CS_HREDRAW, CS_VREDRAW,
    GWLP_USERDATA, HWND_TOPMOST, MA_NOACTIVATE, MSG, SWP_NOACTIVATE, SWP_NOSIZE, SWP_NOZORDER,
    SWP_SHOWWINDOW, SW_HIDE, WM_CLOSE, WM_CONTEXTMENU, WM_DPICHANGED, WM_ERASEBKGND,
    WM_LBUTTONDOWN, WM_MOUSEACTIVATE, WM_MOUSEMOVE, WM_PAINT, WM_RBUTTONUP, WNDCLASSW,
    WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};

use crate::ime_switch::{ComStaGuard, ImeProfileSwitcher, ImeSwitchHook, WM_APP_SWITCH_IME};
use crate::layout::{compute_popup_origin, ScreenRect};
use crate::renderer::{rgb_to_colorref, Renderer};
use crate::tray::{TrayIcon, WM_APP_TRAY};
use crate::{SharedQueue, UiCommand, UiConfig, UiError, UiEvent, WM_APP_COMMAND};

const WINDOW_CLASS_NAME: windows::core::PCWSTR = w!("HallelujahIME_CandidatePopup");
const FALLBACK_CARET_HEIGHT: i32 = 20;
const WM_MOUSELEAVE: u32 = 0x02A3;

struct AppState {
    hwnd: HWND,
    queue: Arc<SharedQueue>,
    event_tx: mpsc::Sender<UiEvent>,
    renderer: Renderer,
    tray: Option<TrayIcon>,
    switch_hook: ImeSwitchHook,
    profile_switcher: ImeProfileSwitcher,
    taskbar_created_msg: u32,
    dpi: u32,
    show_annotations: bool,
    open_settings: Option<crate::Preferences>,
    save_results: Vec<crate::SaveOutcome>,
    settings_error: Option<&'static str>,
    visible: bool,
    hovered_index: Option<usize>,
    tracking_mouse_leave: bool,
    snapshot: Option<PanelSnapshot>,
    last_caret: Option<CaretRect>,
}

impl AppState {
    fn scale(&self) -> f32 {
        self.dpi.max(72) as f32 / 96.0
    }

    fn emit(&self, event: UiEvent) {
        let _ = self.event_tx.send(event);
    }

    fn handle_commands(&mut self) {
        let commands = self.queue.drain();
        if commands.is_empty() {
            return;
        }

        let mut pending_panel: Option<(PanelSnapshot, Option<CaretRect>)> = None;
        let mut pending_caret: Option<CaretRect> = None;
        let mut panel_hidden = false;
        let mut layout_dirty = false;
        let mut theme_changed = false;
        let mut should_quit = false;

        for cmd in commands {
            match cmd {
                UiCommand::UpdatePanel { snapshot, caret } => {
                    pending_panel = Some((snapshot, caret));
                    panel_hidden = false;
                    pending_caret = None;
                }
                UiCommand::UpdateCaret(caret) => {
                    if let Some((_, ref mut panel_caret)) = pending_panel {
                        *panel_caret = Some(caret);
                    } else {
                        pending_caret = Some(caret);
                    }
                }
                UiCommand::HidePanel => {
                    pending_panel = None;
                    pending_caret = None;
                    panel_hidden = true;
                }
                UiCommand::SetShowAnnotationsChecked(checked) => {
                    self.show_annotations = checked;
                    if let Some(ref mut tray) = self.tray {
                        tray.set_show_annotations_checked(checked);
                    }
                    layout_dirty = true;
                }
                UiCommand::SetSwitchShortcut(shortcut) => {
                    self.switch_hook.set_shortcut(shortcut);
                }
                UiCommand::ShowSettings(config) => self.open_settings = Some(config),
                UiCommand::SettingsSaveResult(outcome) => self.save_results.push(outcome),
                UiCommand::SettingsError(message) => self.settings_error = Some(message),
                UiCommand::SetTheme(theme) => {
                    self.renderer.set_theme(theme);
                    theme_changed = true;
                }
                UiCommand::Quit => {
                    should_quit = true;
                }
            }
        }

        if theme_changed {
            let draw_fallback = !apply_dwm_attributes(self.hwnd, self.renderer.theme().border);
            self.renderer.set_fallback_border(draw_fallback);
            if self.visible {
                self.invalidate_and_paint();
            }
        }

        if should_quit {
            // SAFETY: Posts WM_QUIT to break this UI thread's message loop cleanly.
            unsafe {
                PostQuitMessage(0);
            }
            return;
        }

        if panel_hidden {
            self.hide_popup();
            return;
        }

        if let Some((snapshot, caret)) = pending_panel {
            if let Some(c) = caret {
                self.last_caret = Some(c);
            }
            if snapshot.candidates.is_empty() {
                self.hide_popup();
                return;
            }
            if self.snapshot.as_ref().map(|s| s.revision) != Some(snapshot.revision) {
                self.hovered_index = None;
            }
            self.snapshot = Some(snapshot);
            self.apply_layout_and_show();
            return;
        }

        if layout_dirty && self.visible {
            self.apply_layout_and_show();
            return;
        }

        if let Some(caret) = pending_caret {
            self.last_caret = Some(caret);
            if self.visible {
                self.reposition_only();
            }
        }
    }

    fn hide_popup(&mut self) {
        self.snapshot = None;
        self.hovered_index = None;
        self.renderer.clear_scene();
        if self.visible {
            // SAFETY: Valid UI-thread popup window.
            unsafe {
                let _ = ShowWindow(self.hwnd, SW_HIDE);
            }
            self.visible = false;
        }
    }

    fn resolve_caret(&self) -> CaretRect {
        if let Some(caret) = self.last_caret {
            return caret;
        }
        let mut pt = POINT::default();
        // SAFETY: Best-effort cursor fallback when caller supplied no caret rect.
        unsafe {
            let _ = GetCursorPos(&mut pt);
        }
        CaretRect::new(pt.x, pt.y, pt.x, pt.y + FALLBACK_CARET_HEIGHT, self.dpi)
    }

    fn monitor_work_rect_for(caret: CaretRect) -> ScreenRect {
        let pt = POINT {
            x: caret.left,
            y: caret.top,
        };
        let mut info = MONITORINFO {
            cbSize: core::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        // SAFETY: Standard multi-monitor work-area lookup.
        unsafe {
            let hmon = MonitorFromPoint(pt, MONITOR_DEFAULTTONEAREST);
            if GetMonitorInfoW(hmon, &mut info).as_bool() {
                return ScreenRect::new(
                    info.rcWork.left,
                    info.rcWork.top,
                    info.rcWork.right,
                    info.rcWork.bottom,
                );
            }
        }
        ScreenRect::new(0, 0, 1920, 1040)
    }

    fn apply_layout_and_show(&mut self) {
        let Some(snapshot) = self.snapshot.clone() else {
            self.hide_popup();
            return;
        };
        let caret = self.resolve_caret();
        if caret.dpi >= 72 && caret.dpi != self.dpi {
            self.dpi = caret.dpi;
            self.renderer.set_dpi(self.dpi);
        }

        let work = Self::monitor_work_rect_for(caret);
        let scale = self.scale();
        let max_work_width_dip = (work.width().max(1) as f32) / scale;

        let Ok(layout) =
            self.renderer
                .rebuild_layout(&snapshot, self.show_annotations, max_work_width_dip)
        else {
            self.hide_popup();
            return;
        };
        if layout.is_empty() {
            self.hide_popup();
            return;
        }

        // Re-validate hover against the newly rendered cells.
        if let Some(prev) = self.hovered_index {
            if !layout.cells.iter().any(|c| c.index == prev) {
                self.hovered_index = None;
            }
        }

        let px_w = (layout.width * scale).ceil().max(1.0) as i32;
        let px_h = (layout.height * scale).ceil().max(1.0) as i32;
        let (x, y) = compute_popup_origin(caret, px_w, px_h, work);

        let flags = SWP_NOACTIVATE | SWP_SHOWWINDOW;
        // SAFETY: Valid UI-thread topmost non-activating popup window.
        unsafe {
            let _ = SetWindowPos(self.hwnd, HWND_TOPMOST, x, y, px_w, px_h, flags);
        }
        self.visible = true;
        let _ = self.renderer.resize_render_target(px_w as u32, px_h as u32);
        self.invalidate_and_paint();
    }

    fn reposition_only(&mut self) {
        let caret = self.resolve_caret();
        if caret.dpi >= 72 && caret.dpi != self.dpi {
            self.dpi = caret.dpi;
            self.renderer.set_dpi(self.dpi);
            self.apply_layout_and_show();
            return;
        }
        let work = Self::monitor_work_rect_for(caret);
        let scale = self.scale();
        let layout = self.renderer.layout();
        let px_w = (layout.width * scale).ceil().max(1.0) as i32;
        let px_h = (layout.height * scale).ceil().max(1.0) as i32;
        let (x, y) = compute_popup_origin(caret, px_w, px_h, work);

        // SAFETY: Moves window without stealing focus or resizing.
        unsafe {
            let _ = SetWindowPos(
                self.hwnd,
                HWND_TOPMOST,
                x,
                y,
                0,
                0,
                SWP_NOACTIVATE | SWP_NOSIZE | SWP_NOZORDER,
            );
        }
    }

    fn invalidate_and_paint(&self) {
        // SAFETY: Forces immediate repaint on the UI thread to prevent white flash.
        unsafe {
            let _ = InvalidateRect(self.hwnd, None, false);
            let _ = UpdateWindow(self.hwnd);
        }
    }

    fn on_paint(&mut self) {
        let mut ps = PAINTSTRUCT::default();
        let mut rc = windows::Win32::Foundation::RECT::default();
        // SAFETY: Paired BeginPaint/EndPaint on the window inside WM_PAINT.
        unsafe {
            let _ = BeginPaint(self.hwnd, &mut ps);
            let _ = GetClientRect(self.hwnd, &mut rc);
            let w = (rc.right - rc.left).max(1) as u32;
            let h = (rc.bottom - rc.top).max(1) as u32;
            let _ = self.renderer.render(w, h, self.hovered_index);
            let _ = EndPaint(self.hwnd, &ps);
        }
    }

    fn hit_test_lparam(&self, lparam: LPARAM) -> Option<usize> {
        let x = (lparam.0 & 0xFFFF) as i16 as f32;
        let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32;
        let scale = self.scale();
        self.renderer.layout().hit_test_cell(x / scale, y / scale)
    }

    fn on_mouse_move(&mut self, lparam: LPARAM) {
        if !self.tracking_mouse_leave {
            let mut tme = TRACKMOUSEEVENT {
                cbSize: core::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                dwFlags: TME_LEAVE,
                hwndTrack: self.hwnd,
                dwHoverTime: 0,
            };
            // SAFETY: Valid UI-thread HWND.
            unsafe {
                if TrackMouseEvent(&mut tme).is_ok() {
                    self.tracking_mouse_leave = true;
                }
            }
        }
        let hit = self.hit_test_lparam(lparam);
        if hit != self.hovered_index {
            self.hovered_index = hit;
            if let Some(panel) = &self.snapshot {
                self.emit(UiEvent::CandidateHovered {
                    revision: panel.revision,
                    index: hit,
                });
            }
            // SAFETY: Repaints hover pill highlight.
            unsafe {
                let _ = InvalidateRect(self.hwnd, None, false);
            }
        }
    }

    fn on_mouse_leave(&mut self) {
        self.tracking_mouse_leave = false;
        if self.hovered_index.take().is_some() {
            if let Some(panel) = &self.snapshot {
                self.emit(UiEvent::CandidateHovered {
                    revision: panel.revision,
                    index: None,
                });
            }
            // SAFETY: Clears hover pill highlight.
            unsafe {
                let _ = InvalidateRect(self.hwnd, None, false);
            }
        }
    }

    fn on_left_button_down(&self, lparam: LPARAM) {
        if let (Some(panel), Some(index)) = (&self.snapshot, self.hit_test_lparam(lparam)) {
            self.emit(UiEvent::CandidateClicked {
                revision: panel.revision,
                index,
            });
        }
    }

    fn on_dpi_changed(&mut self, wparam: WPARAM) {
        let new_dpi = (wparam.0 & 0xFFFF) as u32;
        if new_dpi >= 72 {
            self.dpi = new_dpi;
            self.renderer.set_dpi(new_dpi);
            if self.visible {
                self.apply_layout_and_show();
            }
        }
    }

    fn on_tray_message(&self, lparam: LPARAM) {
        let msg = (lparam.0 & 0xFFFF) as u32;
        if msg == WM_RBUTTONUP || msg == WM_CONTEXTMENU {
            if let Some(ref tray) = self.tray {
                if let Some(event) = tray.show_context_menu() {
                    self.emit(event);
                }
            }
        }
    }
}

/// Apply Windows 11 rounded corners and subtle border color via DWM.
///
/// Returns `true` if `DWMWA_BORDER_COLOR` succeeded (caller should disable inner fallback border).
fn apply_dwm_attributes(hwnd: HWND, border_rgb: u32) -> bool {
    let pref: DWM_WINDOW_CORNER_PREFERENCE = DWMWCP_ROUND;
    let border_colorref: u32 = rgb_to_colorref(border_rgb);
    // SAFETY: Standard Win11 DWM attribute calls on our popup window.
    unsafe {
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_WINDOW_CORNER_PREFERENCE,
            &pref as *const _ as *const c_void,
            core::mem::size_of::<DWM_WINDOW_CORNER_PREFERENCE>() as u32,
        );
        DwmSetWindowAttribute(
            hwnd,
            DWMWA_BORDER_COLOR,
            &border_colorref as *const _ as *const c_void,
            core::mem::size_of::<u32>() as u32,
        )
        .is_ok()
    }
}

fn win32_err(context: &'static str, err: windows::core::Error) -> UiError {
    UiError::Win32 {
        context,
        code: err.code().0 as u32,
    }
}

pub(crate) fn spawn_ui_thread(
    config: UiConfig,
    queue: Arc<SharedQueue>,
    event_tx: mpsc::Sender<UiEvent>,
) -> Result<thread::JoinHandle<Result<(), UiError>>, UiError> {
    let (ready_tx, ready_rx) = mpsc::sync_channel::<Result<(), UiError>>(1);
    let thread_queue = Arc::clone(&queue);

    let join = thread::Builder::new()
        .name("hallelujah-ui".to_string())
        .spawn(move || run_ui_loop(config, thread_queue, event_tx, ready_tx))
        .map_err(|err| UiError::InitFailed(err.to_string()))?;

    match ready_rx.recv() {
        Ok(Ok(())) => Ok(join),
        Ok(Err(err)) => {
            let _ = join.join();
            Err(err)
        }
        Err(_) => {
            let _ = join.join();
            Err(UiError::InitFailed(
                "UI thread exited before completing initialization".to_string(),
            ))
        }
    }
}

fn run_ui_loop(
    config: UiConfig,
    queue: Arc<SharedQueue>,
    event_tx: mpsc::Sender<UiEvent>,
    ready_tx: mpsc::SyncSender<Result<(), UiError>>,
) -> Result<(), UiError> {
    // SAFETY: All Win32 window, Direct2D, DirectWrite, and tray objects are created
    // and destroyed exclusively on this thread.
    unsafe {
        let _com_guard = ComStaGuard::init();
        let _ = SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);

        let hinstance = GetModuleHandleW(None).map_err(|e| {
            let err = win32_err("GetModuleHandleW", e);
            let _ = ready_tx.send(Err(UiError::InitFailed(err.to_string())));
            err
        })?;

        let wc = WNDCLASSW {
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(wnd_proc),
            hInstance: hinstance.into(),
            lpszClassName: WINDOW_CLASS_NAME,
            ..Default::default()
        };
        let _ = RegisterClassW(&wc);

        let ex_style = WS_EX_NOACTIVATE | WS_EX_TOPMOST | WS_EX_TOOLWINDOW;
        let hwnd = CreateWindowExW(
            ex_style,
            WINDOW_CLASS_NAME,
            w!("HallelujahIME-Win"),
            WS_POPUP,
            0,
            0,
            1,
            1,
            None,
            None,
            hinstance,
            None,
        )
        .map_err(|e| {
            let err = win32_err("CreateWindowExW", e);
            let _ = ready_tx.send(Err(UiError::InitFailed(err.to_string())));
            err
        })?;

        let dwm_border_ok = apply_dwm_attributes(hwnd, config.theme.border);
        let dpi = GetDpiForWindow(hwnd).max(96);

        let renderer = match Renderer::new(hwnd, config.theme, dpi, !dwm_border_ok) {
            Ok(r) => r,
            Err(e) => {
                let _ = DestroyWindow(hwnd);
                let err = win32_err("Renderer::new", e);
                let _ = ready_tx.send(Err(UiError::InitFailed(err.to_string())));
                return Err(err);
            }
        };

        let tray = if config.show_tray {
            TrayIcon::new(hwnd, &config.tray_tooltip, config.initial_show_annotations)
        } else {
            None
        };
        let taskbar_created_msg = RegisterWindowMessageW(w!("TaskbarCreated"));
        let switch_hook = ImeSwitchHook::new(hwnd, config.initial_switch_shortcut);
        let profile_switcher = ImeProfileSwitcher::new();

        let state = Box::new(AppState {
            hwnd,
            queue: Arc::clone(&queue),
            event_tx,
            renderer,
            tray,
            switch_hook,
            profile_switcher,
            taskbar_created_msg,
            dpi,
            show_annotations: config.initial_show_annotations,
            open_settings: None,
            save_results: Vec::new(),
            settings_error: None,
            visible: false,
            hovered_index: None,
            tracking_mouse_leave: false,
            snapshot: None,
            last_caret: None,
        });
        let state_ptr = Box::into_raw(state);
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, state_ptr as isize);

        queue.set_hwnd(hwnd.0 as isize);
        let _ = ready_tx.send(Ok(()));

        // Drain any commands that raced in right as initialization completed.
        (*state_ptr).handle_commands();

        let mut dialog: Option<crate::settings::SettingsDialog> = None;
        let mut checked = config.initial_show_annotations;
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).0 > 0 {
            if !dialog.as_ref().is_some_and(|d| d.handle_message(&msg)) {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
            // Create focusable windows outside the popup's window procedure.
            if let Some(preferences) = (*state_ptr).open_settings.take() {
                if dialog.is_none() {
                    dialog =
                        crate::settings::SettingsDialog::new((*state_ptr).event_tx.clone()).ok();
                }
                if let Some(d) = &dialog {
                    d.show(preferences);
                } else {
                    eprintln!("HallelujahIME-Win: unable to open Preferences window");
                }
            }
            for outcome in (*state_ptr).save_results.drain(..) {
                if let Some(d) = &dialog {
                    d.apply_save_outcome(outcome);
                }
            }
            if checked != (*state_ptr).show_annotations {
                checked = (*state_ptr).show_annotations;
                if let Some(d) = &dialog {
                    d.set_annotations(checked);
                }
            }
            if let Some(message) = (*state_ptr).settings_error.take() {
                if let Some(d) = &dialog {
                    d.show_banner_error(message);
                } else {
                    eprintln!("HallelujahIME-Win: {message}");
                }
            }
        }

        drop(dialog);
        // Deterministic cleanup: clear HWND before dropping state, tray, renderer, and window.
        queue.clear_hwnd();
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
        drop(Box::from_raw(state_ptr));
        let _ = DestroyWindow(hwnd);
    }

    Ok(())
}

unsafe extern "system" fn wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut AppState;
    if !ptr.is_null() {
        let state = &mut *ptr;
        if msg != 0 && msg == state.taskbar_created_msg {
            if let Some(ref mut tray) = state.tray {
                tray.reinstall();
            }
            return LRESULT(0);
        }
        match msg {
            WM_MOUSEACTIVATE => return LRESULT(MA_NOACTIVATE as isize),
            WM_ERASEBKGND => return LRESULT(1),
            WM_PAINT => {
                state.on_paint();
                return LRESULT(0);
            }
            WM_APP_COMMAND => {
                state.handle_commands();
                return LRESULT(0);
            }
            WM_APP_TRAY => {
                state.on_tray_message(lparam);
                return LRESULT(0);
            }
            WM_APP_SWITCH_IME => {
                state.hide_popup();
                let _ = state.profile_switcher.toggle();
                return LRESULT(0);
            }
            WM_MOUSEMOVE => {
                state.on_mouse_move(lparam);
                return LRESULT(0);
            }
            WM_MOUSELEAVE => {
                state.on_mouse_leave();
                return LRESULT(0);
            }
            WM_LBUTTONDOWN => {
                state.on_left_button_down(lparam);
                return LRESULT(0);
            }
            WM_DPICHANGED => {
                state.on_dpi_changed(wparam);
                return LRESULT(0);
            }
            WM_CLOSE => {
                PostQuitMessage(0);
                return LRESULT(0);
            }
            _ => {}
        }
    } else if msg == WM_MOUSEACTIVATE {
        return LRESULT(MA_NOACTIVATE as isize);
    }

    DefWindowProcW(hwnd, msg, wparam, lparam)
}
