//! Win32 system tray icon (`Shell_NotifyIconW`) and right-click context menu.

use windows::core::w;
use windows::Win32::Foundation::{HWND, LPARAM, POINT, WPARAM};
use windows::Win32::Graphics::Gdi::{CreateBitmap, DeleteObject, HBITMAP};
use windows::Win32::UI::Shell::{
    Shell_NotifyIconW, NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NOTIFYICONDATAW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreateIconIndirect, CreatePopupMenu, DestroyIcon, DestroyMenu, GetCursorPos,
    PostMessageW, SetForegroundWindow, TrackPopupMenuEx, HICON, ICONINFO, MF_CHECKED, MF_SEPARATOR,
    MF_STRING, MF_UNCHECKED, TPM_NONOTIFY, TPM_RETURNCMD, TPM_RIGHTBUTTON, WM_NULL,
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
        let hicon = create_verdant_tray_icon();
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

            let _ = AppendMenuW(menu, MF_STRING, IDM_SETTINGS, w!("输入法设置…"));
            let _ = AppendMenuW(menu, MF_SEPARATOR, 0, None);
            let _ = AppendMenuW(
                menu,
                MF_STRING | check_flag,
                IDM_TOGGLE_ANNOTATIONS,
                w!("显示音标与中文释义"),
            );
            let _ = AppendMenuW(
                menu,
                MF_STRING,
                IDM_RELOAD_SUBSTITUTIONS,
                w!("重新加载缩写词库"),
            );
            let _ = AppendMenuW(menu, MF_STRING, IDM_OPEN_DATA_DIR, w!("打开数据文件夹"));
            let _ = AppendMenuW(menu, MF_SEPARATOR, 0, None);
            let _ = AppendMenuW(menu, MF_STRING, IDM_EXIT, w!("退出 HallelujahIME"));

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
        if !self.hicon.is_invalid() {
            // SAFETY: `self.hicon` was created by `CreateIconIndirect` and is owned exclusively here.
            unsafe {
                let _ = DestroyIcon(self.hicon);
            }
            self.hicon = HICON::default();
        }
    }
}

/// Synthesize a crisp 32x32 Verdant emerald rounded-square badge with a white `H` glyph in memory.
fn create_verdant_tray_icon() -> HICON {
    const SIZE: usize = 32;
    const BG_R: u8 = 0x00;
    const BG_G: u8 = 0xA2;
    const BG_B: u8 = 0x6B;
    const RADIUS: f32 = 7.0;

    let mut bgra = vec![0u8; SIZE * SIZE * 4];
    for y in 0..SIZE {
        for x in 0..SIZE {
            // Signed distance to rounded box centered at (15.5, 15.5) with half-extent (14.5, 14.5).
            let dx = (x as f32 - 15.5).abs() - (14.5 - RADIUS);
            let dy = (y as f32 - 15.5).abs() - (14.5 - RADIUS);
            let dist = dx.max(0.0).hypot(dy.max(0.0)) + dx.max(dy).min(0.0) - RADIUS;
            let alpha = (0.5 - dist).clamp(0.0, 1.0);
            if alpha <= 0.0 {
                continue;
            }

            // Crisp geometric 'H' glyph.
            let in_left_bar = (9..=12).contains(&x) && (7..=24).contains(&y);
            let in_right_bar = (19..=22).contains(&x) && (7..=24).contains(&y);
            let in_cross_bar = (12..=19).contains(&x) && (14..=17).contains(&y);
            let is_glyph = in_left_bar || in_right_bar || in_cross_bar;

            let idx = (y * SIZE + x) * 4;
            let a = (alpha * 255.0).round() as u8;
            if is_glyph {
                bgra[idx] = 0xFF;
                bgra[idx + 1] = 0xFF;
                bgra[idx + 2] = 0xFF;
                bgra[idx + 3] = a;
            } else {
                bgra[idx] = BG_B;
                bgra[idx + 1] = BG_G;
                bgra[idx + 2] = BG_R;
                bgra[idx + 3] = a;
            }
        }
    }

    let mask_bytes = [0u8; (SIZE / 8) * SIZE];
    // SAFETY: Creates temporary bitmaps copied into the returned icon by `CreateIconIndirect`.
    unsafe {
        let color_bmp: HBITMAP = CreateBitmap(
            SIZE as i32,
            SIZE as i32,
            1,
            32,
            Some(bgra.as_ptr() as *const core::ffi::c_void),
        );
        if color_bmp.is_invalid() {
            return HICON::default();
        }
        let mask_bmp: HBITMAP = CreateBitmap(
            SIZE as i32,
            SIZE as i32,
            1,
            1,
            Some(mask_bytes.as_ptr() as *const core::ffi::c_void),
        );
        if mask_bmp.is_invalid() {
            let _ = DeleteObject(color_bmp);
            return HICON::default();
        }

        let icon_info = ICONINFO {
            fIcon: true.into(),
            xHotspot: 0,
            yHotspot: 0,
            hbmMask: mask_bmp,
            hbmColor: color_bmp,
        };
        let hicon = CreateIconIndirect(&icon_info).unwrap_or_default();
        let _ = DeleteObject(color_bmp);
        let _ = DeleteObject(mask_bmp);
        hicon
    }
}
