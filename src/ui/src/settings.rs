//! Modeless settings window. The candidate popup always remains non-activating.
use crate::UiEvent;
use hallelujah_protocol::SessionConfig;
use std::sync::mpsc::Sender;
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, WPARAM};
use windows::Win32::Graphics::Gdi::{
    GetStockObject, SetBkColor, SetDCBrushColor, SetTextColor, DC_BRUSH, HDC, WHITE_BRUSH,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Controls::{
    CheckDlgButton, CheckRadioButton, IsDlgButtonChecked, BST_CHECKED, BST_UNCHECKED,
};
use windows::Win32::UI::WindowsAndMessaging::*;

const LIST: i32 = 1011;
const GRID: i32 = 1012;
const DETAILS: i32 = 1013;
const HIGHLIGHT: i32 = 1014;
const SPACE: i32 = 1015;
const VERSION: i32 = 1016;
const LAYOUT_TITLE: i32 = 1017;
const HINT: i32 = 1018;
const INPUT_TITLE: i32 = 1019;

pub(crate) struct SettingsDialog {
    hwnd: HWND,
    // Stable for the lifetime of the window, even when the wrapper moves.
    _events: Box<Sender<UiEvent>>,
}

impl SettingsDialog {
    pub fn new(events: Sender<UiEvent>) -> windows::core::Result<Self> {
        let events = Box::new(events);
        unsafe {
            let hwnd = CreateDialogParamW(
                GetModuleHandleW(None)?,
                PCWSTR(101usize as *const u16),
                None,
                Some(dialog_proc),
                LPARAM(std::ptr::from_ref(&*events) as isize),
            )?;
            let version = windows::core::HSTRING::from(concat!(
                "HallelujahIME  v",
                env!("CARGO_PKG_VERSION")
            ));
            let _ = SetDlgItemTextW(hwnd, VERSION, &version);
            Ok(Self {
                hwnd,
                _events: events,
            })
        }
    }

    fn populate(&self, config: SessionConfig) {
        select_layout(self.hwnd, if config.vertical { LIST } else { GRID });
        self.set_annotations(config.show_annotation);
        check(self.hwnd, HIGHLIGHT, config.highlight_completion);
        check(self.hwnd, SPACE, config.commit_word_with_space);
    }

    pub fn show(&self, config: SessionConfig) {
        unsafe {
            if !IsWindowVisible(self.hwnd).as_bool() {
                self.populate(config);
                let _ = ShowWindow(self.hwnd, SW_SHOW);
            }
            let _ = SetForegroundWindow(self.hwnd);
        }
    }

    pub fn set_annotations(&self, enabled: bool) {
        check(self.hwnd, DETAILS, enabled);
    }

    pub fn handle_message(&self, msg: &MSG) -> bool {
        unsafe {
            IsWindowVisible(self.hwnd).as_bool() && IsDialogMessageW(self.hwnd, msg).as_bool()
        }
    }
}

impl Drop for SettingsDialog {
    fn drop(&mut self) {
        unsafe {
            let _ = DestroyWindow(self.hwnd);
        }
    }
}

fn check(hwnd: HWND, id: i32, value: bool) {
    unsafe {
        let _ = CheckDlgButton(hwnd, id, if value { BST_CHECKED } else { BST_UNCHECKED });
    }
}

fn select_layout(hwnd: HWND, id: i32) {
    let hint = if id == LIST {
        w!("每页 8 词     ↑ ↓ 选词     ← → 翻页")
    } else {
        w!("每行 7 词     ← → 选词     ↓ 展开网格")
    };
    unsafe {
        let _ = CheckRadioButton(hwnd, LIST, GRID, id);
        let _ = SetDlgItemTextW(hwnd, HINT, hint);
    }
}

unsafe extern "system" fn dialog_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> isize {
    match msg {
        WM_INITDIALOG => {
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, lp.0);
            1
        }
        WM_CTLCOLORDLG => GetStockObject(WHITE_BRUSH).0 as isize,
        WM_CTLCOLORSTATIC => {
            let dc = HDC(wp.0 as _);
            let id = GetDlgCtrlID(HWND(lp.0 as _));
            let (fg, bg) = match id {
                LAYOUT_TITLE | INPUT_TITLE => (0x00764F, 0xFFFFFF),
                HINT => (0x126448, 0xE8F6F0),
                VERSION => (0x65726E, 0xFFFFFF),
                _ => (0x25342F, 0xFFFFFF),
            };
            let color = |rgb| COLORREF(crate::renderer::rgb_to_colorref(rgb));
            SetTextColor(dc, color(fg));
            SetBkColor(dc, color(bg));
            SetDCBrushColor(dc, color(bg));
            GetStockObject(DC_BRUSH).0 as isize
        }
        WM_COMMAND if matches!(wp.0 as i32, LIST | GRID) => {
            // BN_CLICKED (high word zero) also covers keyboard selection.
            select_layout(hwnd, wp.0 as i32);
            1
        }
        WM_COMMAND if wp.0 == IDOK.0 as usize => {
            let events = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const Sender<UiEvent>;
            if let Some(tx) = events.as_ref() {
                let checked = |id| IsDlgButtonChecked(hwnd, id) == BST_CHECKED.0;
                let _ = tx.send(UiEvent::SaveSettings(SessionConfig {
                    vertical: !checked(GRID),
                    show_annotation: checked(DETAILS),
                    highlight_completion: checked(HIGHLIGHT),
                    commit_word_with_space: checked(SPACE),
                    ..Default::default()
                }));
            }
            let _ = ShowWindow(hwnd, SW_HIDE);
            1
        }
        WM_CLOSE | WM_COMMAND if msg == WM_CLOSE || wp.0 == IDCANCEL.0 as usize => {
            let _ = ShowWindow(hwnd, SW_HIDE);
            1
        }
        _ => 0,
    }
}

pub(crate) fn report_error(save: bool) {
    let message = if save {
        w!("设置已在本次运行中生效，但无法写入 data\\settings.ini。请检查目录写入权限。")
    } else {
        w!("无法打开设置窗口，请确认程序包含设置资源。")
    };
    unsafe {
        MessageBoxW(None, message, w!("HallelujahIME"), MB_OK | MB_ICONWARNING);
    }
}
