//! Modeless preferences. Real native controls retain keyboard navigation,
//! edit semantics and accessibility. The draft lives until Save or Cancel.
mod paint;

use crate::{Preferences, UiEvent};
use std::{cell::RefCell, sync::mpsc::Sender};
use windows::core::{w, HSTRING, PCWSTR};
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, WPARAM};
use windows::Win32::Graphics::Gdi::{
    GetStockObject, InvalidateRect, SetBkColor, SetTextColor, HDC, WHITE_BRUSH,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Controls::{
    CheckDlgButton, IsDlgButtonChecked, BST_CHECKED, BST_UNCHECKED, DRAWITEMSTRUCT, EM_LIMITTEXT,
    EM_SETCUEBANNER,
};
use windows::Win32::UI::Input::KeyboardAndMouse::EnableWindow;
use windows::Win32::UI::WindowsAndMessaging::*;

const SKINS: [&str; 2] = ["Green - Vertical", "Green - Horizontal"];
const SKIN: i32 = 1011;
const COLUMNS: i32 = 1012;
const DETAILS: i32 = 1013;
const HIGHLIGHT: i32 = 1014;
const SPACE: i32 = 1015;
const PINYIN: i32 = 1016;
const POSITION: i32 = 1017;
const ROWS: i32 = 1030;
const SHORTCUT: i32 = 1031;
const EXPANSION: i32 = 1032;
const ADD: i32 = 1033;
const REMOVE: i32 = 1034;
const PREVIEW: i32 = 1101;

struct State {
    events: Sender<UiEvent>,
    painter: RefCell<Option<paint::Painter>>,
    original: RefCell<Vec<(String, String)>>,
    draft: RefCell<Vec<(String, String)>>,
}

pub(crate) struct SettingsDialog {
    hwnd: HWND,
    // Stable address for GWLP_USERDATA. DestroyWindow runs before this drops.
    state: Box<State>,
}

impl SettingsDialog {
    pub fn new(events: Sender<UiEvent>) -> windows::core::Result<Self> {
        let state = Box::new(State {
            events,
            painter: RefCell::new(Some(paint::Painter::new()?)),
            original: RefCell::default(),
            draft: RefCell::default(),
        });
        let hwnd = unsafe {
            CreateDialogParamW(
                GetModuleHandleW(None)?,
                PCWSTR(101usize as *const u16),
                None,
                Some(dialog_proc),
                LPARAM(std::ptr::from_ref(&*state) as isize),
            )?
        };
        for (which, size) in [(ICON_SMALL, 16), (ICON_BIG, 32)] {
            let icon = crate::tray::app_icon(size);
            unsafe {
                SendMessageW(
                    hwnd,
                    WM_SETICON,
                    WPARAM(which as usize),
                    LPARAM(icon.0 as isize),
                );
            }
        }
        for name in SKINS {
            add_string(hwnd, SKIN, CB_ADDSTRING, name);
        }
        for n in 1..=9 {
            if n >= 5 {
                add_string(hwnd, COLUMNS, CB_ADDSTRING, &n.to_string());
            }
            add_string(hwnd, POSITION, CB_ADDSTRING, &n.to_string());
        }
        for (id, limit, hint) in [
            (SHORTCUT, 64, w!("Shortcut")),
            (EXPANSION, 4096, w!("Expansion")),
        ] {
            send(hwnd, id, EM_LIMITTEXT, limit, 0);
            send(hwnd, id, EM_SETCUEBANNER, 1, hint.as_ptr() as isize);
        }
        set_row_height(hwnd);
        Ok(Self { hwnd, state })
    }

    fn populate(&self, preferences: Preferences) {
        let hwnd = self.hwnd;
        let config = preferences.config;
        for (id, value) in [
            (SKIN, usize::from(!config.vertical)),
            (COLUMNS, config.grid_columns.clamp(5, 9) - 5),
            (POSITION, config.raw_position.clamp(1, 9) - 1),
        ] {
            send(hwnd, id, CB_SETCURSEL, value, 0);
        }
        for (id, value) in [
            (DETAILS, config.show_annotation),
            (HIGHLIGHT, config.highlight_completion),
            (SPACE, config.commit_word_with_space),
            (PINYIN, config.pinyin),
        ] {
            check(hwnd, id, value);
        }
        self.state
            .original
            .replace(preferences.substitutions.clone());
        self.state.draft.replace(preferences.substitutions);
        clear_fields(hwnd);
        self.state.refresh_rows(hwnd, None);
        refresh_controls(hwnd);
    }
    pub fn show(&self, preferences: Preferences) {
        unsafe {
            if !IsWindowVisible(self.hwnd).as_bool() {
                self.populate(preferences);
                let _ = ShowWindow(self.hwnd, SW_SHOW);
            }
            let _ = SetForegroundWindow(self.hwnd);
        }
    }
    pub fn set_annotations(&self, enabled: bool) {
        check(self.hwnd, DETAILS, enabled);
        refresh_controls(self.hwnd);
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

fn send(hwnd: HWND, id: i32, msg: u32, wp: usize, lp: isize) -> isize {
    unsafe { SendDlgItemMessageW(hwnd, id, msg, WPARAM(wp), LPARAM(lp)).0 }
}
fn add_string(hwnd: HWND, id: i32, msg: u32, text: &str) {
    let text = HSTRING::from(text);
    send(hwnd, id, msg, 0, text.as_ptr() as isize);
}
fn index(hwnd: HWND, id: i32) -> usize {
    send(hwnd, id, CB_GETCURSEL, 0, 0).max(0) as usize
}
fn checked(hwnd: HWND, id: i32) -> bool {
    unsafe { IsDlgButtonChecked(hwnd, id) == BST_CHECKED.0 }
}
fn check(hwnd: HWND, id: i32, value: bool) {
    unsafe {
        let _ = CheckDlgButton(hwnd, id, if value { BST_CHECKED } else { BST_UNCHECKED });
    }
}
fn enable(hwnd: HWND, id: i32, enabled: bool) {
    unsafe {
        if let Ok(control) = GetDlgItem(hwnd, id) {
            let _ = EnableWindow(control, enabled);
        }
    }
}
fn set_row_height(hwnd: HWND) {
    let mut area = windows::Win32::Foundation::RECT::default();
    unsafe {
        let dpi = windows::Win32::UI::HiDpi::GetDpiForWindow(hwnd).max(72) as isize;
        for id in [SKIN, COLUMNS, POSITION] {
            send(hwnd, id, CB_SETITEMHEIGHT, usize::MAX, 22 * dpi / 96);
            send(hwnd, id, CB_SETITEMHEIGHT, 0, 26 * dpi / 96);
        }
        if let Ok(list) = GetDlgItem(hwnd, ROWS) {
            let _ = GetClientRect(list, &mut area);
            send(
                hwnd,
                ROWS,
                LB_SETITEMHEIGHT,
                0,
                (area.bottom / 2).max(1) as isize,
            );
        }
    }
}
fn refresh_controls(hwnd: HWND) {
    let grid = index(hwnd, SKIN) == 1;
    for id in [1020, COLUMNS] {
        enable(hwnd, id, grid);
    }
    for id in [1021, POSITION] {
        enable(hwnd, id, checked(hwnd, PINYIN));
    }
    unsafe {
        if let Ok(control) = GetDlgItem(hwnd, PREVIEW) {
            let _ = InvalidateRect(control, None, false);
        }
    }
}
fn field(hwnd: HWND, id: i32) -> String {
    let mut buffer = [0u16; 4097];
    let len = unsafe { GetDlgItemTextW(hwnd, id, &mut buffer) } as usize;
    String::from_utf16_lossy(&buffer[..len])
}
fn clear_fields(hwnd: HWND) {
    for id in [SHORTCUT, EXPANSION] {
        unsafe {
            let _ = SetDlgItemTextW(hwnd, id, w!(""));
        }
    }
    enable(hwnd, ADD, false);
}
impl State {
    fn refresh_rows(&self, hwnd: HWND, select: Option<usize>) {
        send(hwnd, ROWS, LB_RESETCONTENT, 0, 0);
        for (key, value) in self.draft.borrow().iter() {
            add_string(hwnd, ROWS, LB_ADDSTRING, &format!("{key}   {value}"));
        }
        if let Some(i) = select {
            send(hwnd, ROWS, LB_SETCURSEL, i, 0);
        }
        enable(hwnd, REMOVE, select.is_some());
    }
    fn add(&self, hwnd: HWND) -> bool {
        let key = field(hwnd, SHORTCUT).trim().to_ascii_lowercase();
        let expansion = field(hwnd, EXPANSION);
        if key.is_empty()
            || !key.bytes().all(|c| c.is_ascii_alphabetic())
            || expansion.trim().is_empty()
        {
            report_error("Use letters A–Z for the shortcut and enter an expansion.");
            return false;
        }
        let result = self.draft.borrow().binary_search_by(|(k, _)| k.cmp(&key));
        let Err(i) = result else {
            report_error("That shortcut already exists. Remove it before adding a replacement.");
            return false;
        };
        self.draft.borrow_mut().insert(i, (key, expansion));
        self.refresh_rows(hwnd, Some(i));
        clear_fields(hwnd);
        true
    }
    fn command(&self, hwnd: HWND, id: i32, notification: u32) -> isize {
        match (id, notification) {
            (SKIN | COLUMNS, CBN_SELCHANGE) | (PINYIN | DETAILS | HIGHLIGHT, 0) => {
                refresh_controls(hwnd)
            }
            (SHORTCUT | EXPANSION, EN_CHANGE) => enable(
                hwnd,
                ADD,
                !field(hwnd, SHORTCUT).trim().is_empty()
                    && !field(hwnd, EXPANSION).trim().is_empty(),
            ),
            (ROWS, LBN_SELCHANGE) => {
                enable(hwnd, REMOVE, send(hwnd, ROWS, LB_GETCURSEL, 0, 0) >= 0)
            }
            (ADD, 0) => {
                self.add(hwnd);
            }
            (REMOVE, 0) => {
                let i = send(hwnd, ROWS, LB_GETCURSEL, 0, 0) as usize;
                if i < self.draft.borrow().len() {
                    self.draft.borrow_mut().remove(i);
                    self.refresh_rows(hwnd, None);
                }
            }
            (1, 0) => {
                if (!field(hwnd, SHORTCUT).is_empty() || !field(hwnd, EXPANSION).is_empty())
                    && !self.add(hwnd)
                {
                    return 1;
                }
                let config = hallelujah_protocol::SessionConfig {
                    vertical: index(hwnd, SKIN) == 0,
                    grid_columns: index(hwnd, COLUMNS) + 5,
                    show_annotation: checked(hwnd, DETAILS),
                    highlight_completion: checked(hwnd, HIGHLIGHT),
                    commit_word_with_space: checked(hwnd, SPACE),
                    pinyin: checked(hwnd, PINYIN),
                    raw_position: index(hwnd, POSITION) + 1,
                };
                let preferences = Preferences {
                    config,
                    substitutions: self.draft.take(),
                };
                let _ = self.events.send(UiEvent::SaveSettings {
                    preferences,
                    original: self.original.take(),
                });
                unsafe {
                    let _ = ShowWindow(hwnd, SW_HIDE);
                }
            }
            (2, 0) => unsafe {
                let _ = ShowWindow(hwnd, SW_HIDE);
            },
            _ => return 0,
        }
        1
    }
}

unsafe extern "system" fn dialog_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> isize {
    if msg == WM_INITDIALOG {
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, lp.0);
        return 1;
    }
    let Some(state) = (GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const State).as_ref() else {
        return 0;
    };
    match msg {
        WM_CTLCOLORDLG => GetStockObject(WHITE_BRUSH).0 as isize,
        WM_CTLCOLORSTATIC => {
            let dc = HDC(wp.0 as _);
            SetBkColor(dc, COLORREF(0xffffff));
            SetTextColor(dc, COLORREF(crate::renderer::rgb_to_colorref(0x243831)));
            GetStockObject(WHITE_BRUSH).0 as isize
        }
        WM_DRAWITEM => {
            let Some(item) = (lp.0 as *const DRAWITEMSTRUCT).as_ref() else {
                return 0;
            };
            if let Ok(mut painter) = state.painter.try_borrow_mut() {
                if painter
                    .as_ref()
                    .is_none_or(|p| p.draw(hwnd, item, state).is_err())
                {
                    *painter = paint::Painter::new().ok();
                    if let Some(p) = painter.as_ref() {
                        let _ = p.draw(hwnd, item, state);
                    }
                }
            }
            1
        }
        WM_COMMAND => state.command(hwnd, (wp.0 & 0xffff) as i32, (wp.0 >> 16) as u32),
        WM_CLOSE => state.command(hwnd, IDCANCEL.0, 0),
        WM_DPICHANGED => {
            let _ = PostMessageW(hwnd, WM_APP + 12, WPARAM(0), LPARAM(0));
            0
        }
        msg if msg == WM_APP + 12 => {
            set_row_height(hwnd);
            1
        }
        _ => 0,
    }
}

pub(crate) fn report_error(message: &str) {
    unsafe {
        MessageBoxW(
            None,
            &HSTRING::from(message),
            w!("Hallelujah Preferences"),
            MB_OK | MB_ICONWARNING,
        );
    }
}
