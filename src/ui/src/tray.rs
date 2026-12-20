//! Win32 system tray icon (`Shell_NotifyIconW`) and right-click context menu.

use windows::core::w;
use windows::Win32::Foundation::{HWND, LPARAM, POINT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Shell::{
    Shell_NotifyIconW, NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NOTIFYICONDATAW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, DestroyMenu, GetCursorPos, PostMessageW, SetForegroundWindow,
    TrackPopupMenuEx, HICON, MF_CHECKED, MF_SEPARATOR, MF_STRING, MF_UNCHECKED, TPM_NONOTIFY,
    TPM_RETURNCMD, TPM_RIGHTBUTTON, WM_NULL,
};

use crate::UiEvent;

/// Custom tray callback message dispatched to the hidden popup window.
pub(crate) const WM_APP_TRAY: u32 = windows::Win32::UI::WindowsAndMessaging::WM_APP + 2;

const TRAY_ICON_ID: u32 = 1;
const IDM_TOGGLE_ANNOTATIONS: usize = 1001;
const IDM_RELOAD_SUBSTITUTIONS: usize = 1002;
const IDM_OPEN_DATA_DIR: usize = 1003;
const IDM_SETTINGS: usize = 1005;
const IDM_EXIT: usize = 1004;

/// Owns the system tray icon handle and unregisters it via `NIM_DELETE` on drop.
pub(crate) struct TrayIcon {
    hwnd: HWND,
    hicon: HICON,
    tooltip: String,
    show_annotations_checked: bool,
    installed: bool,
}

impl TrayIcon {
    pub(crate) fn new(hwnd: HWND, tooltip: &str, show_annotations_checked: bool) -> Option<Self> {
        let hicon = app_icon(32);
        if hicon.is_invalid() {
            return None;
        }
        let mut tray = Self {
            hwnd,
            hicon,
            tooltip: tooltip.to_string(),
            show_annotations_checked,
            installed: false,
        };
        tray.install();
        Some(tray)
    }

    pub(crate) fn set_show_annotations_checked(&mut self, checked: bool) {
        self.show_annotations_checked = checked;
    }

    /// Re-add the tray icon (e.g., after `TaskbarCreated` when Explorer restarts).
    pub(crate) fn reinstall(&mut self) {
        self.install();
    }

    fn install(&mut self) {
        let nid = self.build_notify_data();
        // SAFETY: `self.hwnd` and `self.hicon` remain valid while `TrayIcon` is alive.
        let ok = unsafe { Shell_NotifyIconW(NIM_ADD, &nid) };
        self.installed = ok.as_bool();
    }

    fn build_notify_data(&self) -> NOTIFYICONDATAW {
        let mut nid = NOTIFYICONDATAW {
            cbSize: core::mem::size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: self.hwnd,
            uID: TRAY_ICON_ID,
            uFlags: NIF_MESSAGE | NIF_ICON | NIF_TIP,
            uCallbackMessage: WM_APP_TRAY,
            hIcon: self.hicon,
            ..Default::default()
        };
        let encoded: Vec<u16> = self.tooltip.encode_utf16().collect();
        let max_len = nid.szTip.len().saturating_sub(1);
        for (dst, &ch) in nid.szTip.iter_mut().zip(encoded.iter().take(max_len)) {
            *dst = ch;
        }
        nid
    }

    /// Display the right-click context menu at the cursor position and return the selected event.
    pub(crate) fn show_context_menu(&self) -> Option<UiEvent> {
        // SAFETY: Standard Win32 popup menu sequence on the UI thread owning `self.hwnd`.
        unsafe {
            let menu = CreatePopupMenu().ok()?;
            let check_flag = if self.show_annotations_checked {
                MF_CHECKED
            } else {
                MF_UNCHECKED
            };

            let _ = AppendMenuW(menu, MF_STRING, IDM_SETTINGS, w!("Preferences…"));
            let _ = AppendMenuW(menu, MF_SEPARATOR, 0, None);
            let _ = AppendMenuW(
                menu,
                MF_STRING | check_flag,
                IDM_TOGGLE_ANNOTATIONS,
                w!("Show pronunciation and translations"),
            );
            let _ = AppendMenuW(
                menu,
                MF_STRING,
                IDM_RELOAD_SUBSTITUTIONS,
                w!("Reload substitutions"),
            );
            let _ = AppendMenuW(menu, MF_STRING, IDM_OPEN_DATA_DIR, w!("Open data folder"));
            let _ = AppendMenuW(menu, MF_SEPARATOR, 0, None);
            let _ = AppendMenuW(menu, MF_STRING, IDM_EXIT, w!("Exit HallelujahIME"));

            let mut pt = POINT::default();
            let _ = GetCursorPos(&mut pt);
            // Microsoft-documented requirement so clicking outside dismisses the tray menu cleanly.
            let _ = SetForegroundWindow(self.hwnd);
            let cmd = TrackPopupMenuEx(
                menu,
                (TPM_RETURNCMD | TPM_RIGHTBUTTON | TPM_NONOTIFY).0,
                pt.x,
                pt.y,
                self.hwnd,
                None,
            );
            let _ = PostMessageW(self.hwnd, WM_NULL, WPARAM(0), LPARAM(0));
            let _ = DestroyMenu(menu);

            match cmd.0 as usize {
                IDM_TOGGLE_ANNOTATIONS => Some(UiEvent::TrayToggleAnnotations),
                IDM_RELOAD_SUBSTITUTIONS => Some(UiEvent::TrayReloadSubstitutions),
                IDM_OPEN_DATA_DIR => Some(UiEvent::TrayOpenDataDir),
                IDM_SETTINGS => Some(UiEvent::TraySettings),
                IDM_EXIT => Some(UiEvent::TrayExit),
                _ => None,
            }
        }
    }
}

impl Drop for TrayIcon {
    fn drop(&mut self) {
        if self.installed {
            let nid = self.build_notify_data();
            // SAFETY: Best-effort cleanup of our registered tray icon.
            unsafe {
                let _ = Shell_NotifyIconW(NIM_DELETE, &nid);
            }
            self.installed = false;
        }
    }
}

/// Explorer, the tray, and the dialog share the application's icon group.
/// LR_SHARED icons belong to the system and must not be destroyed.
pub(crate) fn app_icon(size: i32) -> HICON {
    use windows::Win32::UI::WindowsAndMessaging::{LoadImageW, IMAGE_ICON, LR_SHARED};
    unsafe {
        GetModuleHandleW(None)
            .and_then(|instance| {
                LoadImageW(
                    instance,
                    windows::core::PCWSTR(100usize as *const u16),
                    IMAGE_ICON,
                    size,
                    size,
                    LR_SHARED,
                )
            })
            .map(|handle| HICON(handle.0))
            .unwrap_or_default()
    }
}
