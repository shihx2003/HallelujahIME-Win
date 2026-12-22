//! Global customizable IME switch shortcut (`WH_KEYBOARD_LL`) and silent
//! bidirectional Windows TSF profile switcher (`ITfInputProcessorProfileMgr`).
//!
//! All Win32 hooks and COM objects live exclusively on the dedicated UI thread.

use std::cell::RefCell;

use hallelujah_protocol::{ShortcutModifiers, SwitchShortcut};

/// Posted by the low-level keyboard hook to the hidden popup HWND when the
/// configured IME switch shortcut fires.
#[cfg(windows)]
pub(crate) const WM_APP_SWITCH_IME: u32 = windows::Win32::UI::WindowsAndMessaging::WM_APP + 3;

/// Posted by the low-level keyboard hook to the Preferences HWND while the user
/// is recording a custom shortcut.
///
/// Encoding in `(wparam, lparam)`:
/// - `wparam == 0`: cancel recording (`Esc`)
/// - `wparam == 1`: recorded `SwitchShortcut::Disabled` (`Backspace`/`Delete`)
/// - `wparam == 2`: recorded `SwitchShortcut::BothShifts`
/// - `wparam == 3`: recorded `SwitchShortcut::SingleKey(lparam as u16)`
/// - `wparam == 4`: recorded `SwitchShortcut::Chord { modifiers: (lparam >> 16) as u8, vk: lparam as u16 }`
#[cfg(windows)]
pub(crate) const WM_APP_RECORDED_SHORTCUT: u32 =
    windows::Win32::UI::WindowsAndMessaging::WM_APP + 4;

const VK_BACK: u16 = 0x08;
const VK_ESCAPE: u16 = 0x1B;
const VK_DELETE: u16 = 0x2E;
const VK_LWIN: u16 = 0x5B;
const VK_RWIN: u16 = 0x5C;
const VK_LSHIFT: u16 = 0xA0;
const VK_RSHIFT: u16 = 0xA1;
const VK_LCONTROL: u16 = 0xA2;
const VK_RCONTROL: u16 = 0xA3;
const VK_LMENU: u16 = 0xA4;
const VK_RMENU: u16 = 0xA5;
#[cfg(windows)]
const VK_NONAME: u16 = 0xFC;

/// Decision produced by [`HookMatcher::on_key`] for a single physical key event.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum HookDecision {
    Pass,
    Swallow,
    Trigger { swallow: bool, mask_modifiers: bool },
}

/// Outcome produced by [`RecorderMatcher::on_key`] while recording a new shortcut.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RecordDecision {
    Ignore {
        swallow: bool,
    },
    Cancel {
        swallow: bool,
    },
    Recorded {
        shortcut: SwitchShortcut,
        swallow: bool,
    },
}

/// Pure, unit-testable physical key tracker for the active [`SwitchShortcut`].
#[derive(Debug, Clone, Default)]
pub(crate) struct HookMatcher {
    shortcut: SwitchShortcut,
    lshift: bool,
    rshift: bool,
    lctrl: bool,
    rctrl: bool,
    lalt: bool,
    ralt: bool,
    lwin: bool,
    rwin: bool,
    swallow_up_vk: Option<u16>,
    both_shifts_fired: bool,
    other_since_shift: bool,
    armed_mod_chord: bool,
    other_since_any_mod: bool,
    solo_armed_vk: Option<u16>,
}

impl HookMatcher {
    pub(crate) fn new(shortcut: SwitchShortcut) -> Self {
        Self {
            shortcut,
            ..Self::default()
        }
    }

    pub(crate) fn set_shortcut(&mut self, shortcut: SwitchShortcut) {
        self.shortcut = shortcut;
        self.reset_transient();
    }

    pub(crate) fn reset_transient(&mut self) {
        self.swallow_up_vk = None;
        self.both_shifts_fired = false;
        self.other_since_shift = false;
        self.armed_mod_chord = false;
        self.other_since_any_mod = false;
        self.solo_armed_vk = None;
    }

    fn current_mods(&self) -> ShortcutModifiers {
        let mut m = ShortcutModifiers::NONE;
        if self.shift() {
            m |= ShortcutModifiers::SHIFT;
        }
        if self.ctrl() {
            m |= ShortcutModifiers::CTRL;
        }
        if self.alt() {
            m |= ShortcutModifiers::ALT;
        }
        m
    }

    fn shift(&self) -> bool {
        self.lshift || self.rshift
    }

    fn ctrl(&self) -> bool {
        self.lctrl || self.rctrl
    }

    fn alt(&self) -> bool {
        self.lalt || self.ralt
    }

    fn win(&self) -> bool {
        self.lwin || self.rwin
    }

    fn update_modifier(&mut self, vk: u16, is_down: bool) -> bool {
        match vk {
            VK_LSHIFT => self.lshift = is_down,
            VK_RSHIFT => self.rshift = is_down,
            VK_LCONTROL => self.lctrl = is_down,
            VK_RCONTROL => self.rctrl = is_down,
            VK_LMENU => self.lalt = is_down,
            VK_RMENU => self.ralt = is_down,
            VK_LWIN => self.lwin = is_down,
            VK_RWIN => self.rwin = is_down,
            _ => return false,
        }
        true
    }

    pub(crate) fn on_key(&mut self, vk: u16, is_down: bool) -> HookDecision {
        // Swallow matching KeyUp for a trigger key whose KeyDown we swallowed.
        if !is_down && self.swallow_up_vk == Some(vk) {
            self.swallow_up_vk = None;
            return HookDecision::Swallow;
        }

        let prev_lshift = self.lshift;
        let prev_rshift = self.rshift;
        let was_modifier = self.update_modifier(vk, is_down);

        // Track whether any non-modifier key occurred while modifiers were held.
        if is_down && !was_modifier {
            if self.shift() {
                self.other_since_shift = true;
            }
            if !self.current_mods().is_empty() || self.win() {
                self.other_since_any_mod = true;
                self.armed_mod_chord = false;
            }
            if self.solo_armed_vk.is_some() && self.solo_armed_vk != Some(vk) {
                self.solo_armed_vk = None;
            }
        } else if is_down && !matches!(vk, VK_LSHIFT | VK_RSHIFT) {
            if self.shift() {
                self.other_since_shift = true;
            }
            if self.solo_armed_vk.is_some() && self.solo_armed_vk != Some(vk) {
                self.solo_armed_vk = None;
            }
        }
        if !self.lshift && !self.rshift {
            self.both_shifts_fired = false;
            self.other_since_shift = false;
        }
        let all_mods_up = self.current_mods().is_empty() && !self.win();

        match self.shortcut {
            SwitchShortcut::Disabled => {
                if all_mods_up {
                    self.other_since_any_mod = false;
                    self.armed_mod_chord = false;
                }
                HookDecision::Pass
            }

            SwitchShortcut::ModifierChord(target) => {
                let mut decision = HookDecision::Pass;
                if was_modifier {
                    if is_down {
                        if !self.other_since_any_mod && !self.win() {
                            let cur = self.current_mods();
                            if cur == target {
                                self.armed_mod_chord = true;
                            } else if (cur.bits() & !target.bits()) != 0 {
                                // An extra modifier outside the target chord was pressed.
                                self.armed_mod_chord = false;
                                self.other_since_any_mod = true;
                            }
                        } else {
                            self.armed_mod_chord = false;
                        }
                    } else if self.armed_mod_chord && !self.other_since_any_mod {
                        // First modifier released after clean chord hold -> trigger once.
                        self.armed_mod_chord = false;
                        self.other_since_any_mod = true;
                        decision = HookDecision::Trigger {
                            swallow: false,
                            mask_modifiers: true,
                        };
                    }
                }
                if all_mods_up {
                    self.other_since_any_mod = false;
                    self.armed_mod_chord = false;
                }
                decision
            }

            SwitchShortcut::BothShifts => {
                if is_down
                    && matches!(vk, VK_LSHIFT | VK_RSHIFT)
                    && self.lshift
                    && self.rshift
                    && !self.ctrl()
                    && !self.alt()
                    && !self.win()
                    && !self.other_since_shift
                    && !self.both_shifts_fired
                    && !(prev_lshift && prev_rshift)
                {
                    self.both_shifts_fired = true;
                    return HookDecision::Trigger {
                        swallow: false,
                        mask_modifiers: true,
                    };
                }
                HookDecision::Pass
            }

            SwitchShortcut::SingleKey(target) if target == SwitchShortcut::VK_CAPITAL => {
                if is_down
                    && vk == SwitchShortcut::VK_CAPITAL
                    && !self.shift()
                    && !self.ctrl()
                    && !self.alt()
                    && !self.win()
                {
                    if self.swallow_up_vk == Some(vk) {
                        return HookDecision::Swallow;
                    }
                    self.swallow_up_vk = Some(vk);
                    return HookDecision::Trigger {
                        swallow: true,
                        mask_modifiers: false,
                    };
                }
                HookDecision::Pass
            }

            SwitchShortcut::SingleKey(target)
                if matches!(target, SwitchShortcut::VK_RMENU | SwitchShortcut::VK_RSHIFT) =>
            {
                if vk == target {
                    if is_down {
                        let no_other_mods = match target {
                            SwitchShortcut::VK_RMENU => {
                                !self.shift() && !self.ctrl() && !self.lalt && !self.win()
                            }
                            SwitchShortcut::VK_RSHIFT => {
                                !self.lshift && !self.ctrl() && !self.alt() && !self.win()
                            }
                            _ => false,
                        };
                        if no_other_mods && self.solo_armed_vk.is_none() {
                            self.solo_armed_vk = Some(target);
                        }
                        return HookDecision::Pass;
                    } else if self.solo_armed_vk == Some(target) {
                        self.solo_armed_vk = None;
                        return HookDecision::Trigger {
                            swallow: false,
                            mask_modifiers: target == SwitchShortcut::VK_RMENU,
                        };
                    }
                } else if is_down && was_modifier {
                    self.solo_armed_vk = None;
                }
                HookDecision::Pass
            }

            SwitchShortcut::SingleKey(_) => HookDecision::Pass,

            SwitchShortcut::Chord {
                modifiers,
                vk: target,
            } => {
                if is_down && !was_modifier && vk == target {
                    let mods_match = self.shift() == modifiers.shift()
                        && self.ctrl() == modifiers.ctrl()
                        && self.alt() == modifiers.alt()
                        && !self.win();
                    if mods_match {
                        if self.swallow_up_vk == Some(vk) {
                            return HookDecision::Swallow;
                        }
                        self.swallow_up_vk = Some(vk);
                        return HookDecision::Trigger {
                            swallow: true,
                            mask_modifiers: modifiers.shift() || modifiers.alt(),
                        };
                    }
                }
                HookDecision::Pass
            }
        }
    }
}

/// Pure, unit-testable shortcut recorder matching the exact same key semantics
/// as [`HookMatcher`].
#[derive(Debug, Clone, Default)]
pub(crate) struct RecorderMatcher {
    lshift: bool,
    rshift: bool,
    lctrl: bool,
    rctrl: bool,
    lalt: bool,
    ralt: bool,
    lwin: bool,
    rwin: bool,
    solo_candidate_vk: Option<u16>,
    other_since_shift: bool,
    peak_mods: ShortcutModifiers,
    other_since_any_mod: bool,
    swallow_up_vk: Option<u16>,
}

impl RecorderMatcher {
    pub(crate) fn reset(&mut self) {
        *self = Self::default();
    }

    fn shift(&self) -> bool {
        self.lshift || self.rshift
    }

    fn ctrl(&self) -> bool {
        self.lctrl || self.rctrl
    }

    fn alt(&self) -> bool {
        self.lalt || self.ralt
    }

    fn win(&self) -> bool {
        self.lwin || self.rwin
    }

    fn modifiers(&self) -> ShortcutModifiers {
        let mut m = ShortcutModifiers::NONE;
        if self.shift() {
            m |= ShortcutModifiers::SHIFT;
        }
        if self.ctrl() {
            m |= ShortcutModifiers::CTRL;
        }
        if self.alt() {
            m |= ShortcutModifiers::ALT;
        }
        m
    }

    fn update_modifier(&mut self, vk: u16, is_down: bool) -> bool {
        match vk {
            VK_LSHIFT => self.lshift = is_down,
            VK_RSHIFT => self.rshift = is_down,
            VK_LCONTROL => self.lctrl = is_down,
            VK_RCONTROL => self.rctrl = is_down,
            VK_LMENU => self.lalt = is_down,
            VK_RMENU => self.ralt = is_down,
            VK_LWIN => self.lwin = is_down,
            VK_RWIN => self.rwin = is_down,
            _ => return false,
        }
        true
    }

    pub(crate) fn on_key(&mut self, vk: u16, is_down: bool) -> RecordDecision {
        if !is_down && self.swallow_up_vk == Some(vk) {
            self.swallow_up_vk = None;
            return RecordDecision::Ignore { swallow: true };
        }

        let was_modifier = self.update_modifier(vk, is_down);

        if is_down && !matches!(vk, VK_LSHIFT | VK_RSHIFT) && self.shift() {
            self.other_since_shift = true;
        }
        if !self.lshift && !self.rshift {
            self.other_since_shift = false;
        }

        if is_down && vk == VK_ESCAPE {
            self.swallow_up_vk = Some(vk);
            return RecordDecision::Cancel { swallow: true };
        }

        if is_down
            && matches!(vk, VK_BACK | VK_DELETE)
            && !self.shift()
            && !self.ctrl()
            && !self.alt()
            && !self.win()
        {
            self.swallow_up_vk = Some(vk);
            return RecordDecision::Recorded {
                shortcut: SwitchShortcut::Disabled,
                swallow: true,
            };
        }

        // Simultaneous Left Shift + Right Shift.
        if is_down
            && matches!(vk, VK_LSHIFT | VK_RSHIFT)
            && self.lshift
            && self.rshift
            && !self.ctrl()
            && !self.alt()
            && !self.win()
            && !self.other_since_shift
        {
            self.solo_candidate_vk = None;
            return RecordDecision::Recorded {
                shortcut: SwitchShortcut::BothShifts,
                swallow: false,
            };
        }

        // Single-key candidates (Right Alt / Right Shift) and modifier-only chords
        // (Ctrl+Shift, Alt+Shift, Ctrl+Alt) record cleanly on release if no other key intervened.
        if was_modifier {
            if is_down {
                if !self.other_since_any_mod && !self.win() {
                    self.peak_mods |= self.modifiers();
                } else {
                    self.peak_mods = ShortcutModifiers::NONE;
                }
                let solo_ok = match vk {
                    SwitchShortcut::VK_RMENU => {
                        !self.shift() && !self.ctrl() && !self.lalt && !self.win()
                    }
                    SwitchShortcut::VK_RSHIFT => {
                        !self.lshift && !self.ctrl() && !self.alt() && !self.win()
                    }
                    _ => false,
                };
                self.solo_candidate_vk = if solo_ok { Some(vk) } else { None };
            } else {
                let all_up = self.modifiers().is_empty() && !self.win();
                if !self.other_since_any_mod && !self.win() && self.peak_mods.count() >= 2 {
                    let captured = self.peak_mods;
                    self.peak_mods = ShortcutModifiers::NONE;
                    self.solo_candidate_vk = None;
                    self.other_since_any_mod = true;
                    return RecordDecision::Recorded {
                        shortcut: SwitchShortcut::ModifierChord(captured),
                        swallow: false,
                    };
                }
                if self.solo_candidate_vk == Some(vk) {
                    self.solo_candidate_vk = None;
                    self.peak_mods = ShortcutModifiers::NONE;
                    return RecordDecision::Recorded {
                        shortcut: SwitchShortcut::SingleKey(vk),
                        swallow: false,
                    };
                }
                if all_up {
                    self.peak_mods = ShortcutModifiers::NONE;
                    self.other_since_any_mod = false;
                }
            }
            return RecordDecision::Ignore { swallow: false };
        }

        // Any non-modifier key down disarms pending solo modifier / modifier-only chord capture.
        if is_down {
            self.solo_candidate_vk = None;
            self.peak_mods = ShortcutModifiers::NONE;
            self.other_since_any_mod = true;
            let mods = self.modifiers();
            if mods.is_empty() && !self.win() && vk == SwitchShortcut::VK_CAPITAL {
                self.swallow_up_vk = Some(vk);
                return RecordDecision::Recorded {
                    shortcut: SwitchShortcut::SingleKey(SwitchShortcut::VK_CAPITAL),
                    swallow: true,
                };
            }
            if !mods.is_empty() && !self.win() && SwitchShortcut::is_allowed_chord_vk(vk) {
                self.swallow_up_vk = Some(vk);
                return RecordDecision::Recorded {
                    shortcut: SwitchShortcut::Chord {
                        modifiers: mods,
                        vk,
                    },
                    swallow: true,
                };
            }
            return RecordDecision::Ignore { swallow: true };
        }

        RecordDecision::Ignore { swallow: false }
    }
}

/// Encodes a [`SwitchShortcut`] into `(wparam, lparam)` for `WM_APP_RECORDED_SHORTCUT`.
#[cfg(windows)]
pub(crate) fn encode_recorded_msg(shortcut: Option<SwitchShortcut>) -> (usize, isize) {
    match shortcut {
        None => (0, 0),
        Some(SwitchShortcut::Disabled) => (1, 0),
        Some(SwitchShortcut::BothShifts) => (2, 0),
        Some(SwitchShortcut::SingleKey(vk)) => (3, vk as isize),
        Some(SwitchShortcut::Chord { modifiers, vk }) => (
            4,
            (((modifiers.bits() as usize) << 16) | (vk as usize)) as isize,
        ),
        Some(SwitchShortcut::ModifierChord(modifiers)) => (5, modifiers.bits() as isize),
    }
}

/// Decodes `(wparam, lparam)` from `WM_APP_RECORDED_SHORTCUT`.
#[cfg(windows)]
pub(crate) fn decode_recorded_msg(wparam: usize, lparam: isize) -> Option<SwitchShortcut> {
    match wparam {
        1 => Some(SwitchShortcut::Disabled),
        2 => Some(SwitchShortcut::BothShifts),
        3 => Some(SwitchShortcut::SingleKey(lparam as u16)),
        4 => {
            let bits = ((lparam as usize) >> 16) as u8;
            let vk = (lparam as usize & 0xFFFF) as u16;
            Some(SwitchShortcut::Chord {
                modifiers: ShortcutModifiers(bits),
                vk,
            })
        }
        5 => Some(SwitchShortcut::ModifierChord(ShortcutModifiers(
            lparam as u8,
        ))),
        _ => None,
    }
}

#[cfg(windows)]
mod win {
    use super::*;

    use windows::core::{GUID, HRESULT};
    use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, WPARAM};
    use windows::Win32::System::Com::{
        CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_INPROC_SERVER,
        COINIT_APARTMENTTHREADED,
    };
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        SendInput, HKL, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_KEYUP, VIRTUAL_KEY,
    };
    use windows::Win32::UI::TextServices::{
        CLSID_TF_InputProcessorProfiles, ITfInputProcessorProfileMgr, GUID_TFCAT_TIP_KEYBOARD,
        TF_INPUTPROCESSORPROFILE, TF_IPPMF_DONTCARECURRENTINPUTLANGUAGE, TF_IPPMF_FORSESSION,
        TF_IPP_FLAG_ENABLED, TF_PROFILETYPE_INPUTPROCESSOR, TF_PROFILETYPE_KEYBOARDLAYOUT,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        CallNextHookEx, PostMessageW, SetWindowsHookExW, UnhookWindowsHookEx, HHOOK,
        KBDLLHOOKSTRUCT, LLKHF_INJECTED, WH_KEYBOARD_LL, WM_KEYDOWN, WM_KEYUP, WM_SYSKEYDOWN,
        WM_SYSKEYUP,
    };

    // Must match `src/tsf/src/guids.hpp`.
    const HALLELUJAH_CLSID: GUID = GUID::from_u128(0x48148668_C148_465F_8FC7_B2155FC11465);
    const HALLELUJAH_PROFILE_GUID: GUID = GUID::from_u128(0xE9BE87DC_EA16_4701_9FD0_316BD4B68538);
    const HALLELUJAH_LANGID: u16 = 0x0409; // en-US
    const ZH_CN_LANGID: u16 = 0x0804;
    const LANG_CHINESE_PRIMARY: u16 = 0x04;

    struct HookTls {
        hook: HHOOK,
        target_hwnd: HWND,
        recorder_hwnd: HWND,
        matcher: HookMatcher,
        recorder: RecorderMatcher,
    }

    impl Default for HookTls {
        fn default() -> Self {
            Self {
                hook: HHOOK::default(),
                target_hwnd: HWND::default(),
                recorder_hwnd: HWND::default(),
                matcher: HookMatcher::new(SwitchShortcut::Disabled),
                recorder: RecorderMatcher::default(),
            }
        }
    }

    thread_local! {
        static HOOK_TLS: RefCell<HookTls> = RefCell::new(HookTls::default());
    }

    fn send_modifier_mask_key() {
        let inputs = [INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: VIRTUAL_KEY(VK_NONAME),
                    wScan: 0,
                    dwFlags: KEYEVENTF_KEYUP,
                    time: 0,
                    dwExtraInfo: 0,
                },
            },
        }];
        // SAFETY: Valid single-element stack `INPUT` array. `VK_NONAME` (0xFC) is an
        // unassigned virtual key that prevents Microsoft Pinyin / menu bars from
        // treating a released Shift/Alt chord modifier as a standalone tap.
        unsafe {
            let _ = SendInput(&inputs, core::mem::size_of::<INPUT>() as i32);
        }
    }

    fn ensure_hook_sync(tls: &mut HookTls) {
        let need_hook = !tls.target_hwnd.is_invalid()
            && (tls.matcher.shortcut != SwitchShortcut::Disabled
                || !tls.recorder_hwnd.is_invalid());
        if need_hook && tls.hook.is_invalid() {
            unsafe {
                let hinst = GetModuleHandleW(None)
                    .map(HINSTANCE::from)
                    .unwrap_or_default();
                if let Ok(hhook) =
                    SetWindowsHookExW(WH_KEYBOARD_LL, Some(low_level_keyboard_proc), hinst, 0)
                {
                    tls.hook = hhook;
                }
            }
        } else if !need_hook && !tls.hook.is_invalid() {
            unsafe {
                let _ = UnhookWindowsHookEx(tls.hook);
            }
            tls.hook = HHOOK::default();
            tls.matcher.reset_transient();
            tls.recorder.reset();
        }
    }

    unsafe extern "system" fn low_level_keyboard_proc(
        code: i32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        if code >= 0 && lparam.0 != 0 {
            let info = &*(lparam.0 as *const KBDLLHOOKSTRUCT);
            // Never react to synthetic/injected keys (including our own VK_NONAME mask).
            if (info.flags.0 & LLKHF_INJECTED.0) == 0 {
                let msg = wparam.0 as u32;
                let is_down = matches!(msg, WM_KEYDOWN | WM_SYSKEYDOWN);
                let is_up = matches!(msg, WM_KEYUP | WM_SYSKEYUP);
                if is_down || is_up {
                    let vk = info.vkCode as u16;
                    let mut swallow = false;
                    let mut mask_mods = false;
                    let mut post_switch: Option<HWND> = None;
                    let mut post_record: Option<(HWND, usize, isize)> = None;

                    HOOK_TLS.with(|cell| {
                        if let Ok(mut tls) = cell.try_borrow_mut() {
                            if !tls.recorder_hwnd.is_invalid() {
                                let rec_hwnd = tls.recorder_hwnd;
                                match tls.recorder.on_key(vk, is_down) {
                                    RecordDecision::Ignore { swallow: sw } => swallow = sw,
                                    RecordDecision::Cancel { swallow: sw } => {
                                        swallow = sw;
                                        let (wp, lp) = encode_recorded_msg(None);
                                        post_record = Some((rec_hwnd, wp, lp));
                                    }
                                    RecordDecision::Recorded {
                                        shortcut,
                                        swallow: sw,
                                    } => {
                                        swallow = sw;
                                        let (wp, lp) = encode_recorded_msg(Some(shortcut));
                                        post_record = Some((rec_hwnd, wp, lp));
                                    }
                                }
                            } else {
                                match tls.matcher.on_key(vk, is_down) {
                                    HookDecision::Pass => {}
                                    HookDecision::Swallow => swallow = true,
                                    HookDecision::Trigger {
                                        swallow: sw,
                                        mask_modifiers,
                                    } => {
                                        swallow = sw;
                                        mask_mods = mask_modifiers;
                                        if !tls.target_hwnd.is_invalid() {
                                            post_switch = Some(tls.target_hwnd);
                                        }
                                    }
                                }
                            }
                        }
                    });

                    if mask_mods {
                        send_modifier_mask_key();
                    }
                    if let Some((rec_hwnd, wp, lp)) = post_record {
                        let _ = PostMessageW(
                            rec_hwnd,
                            WM_APP_RECORDED_SHORTCUT,
                            WPARAM(wp),
                            LPARAM(lp),
                        );
                    } else if let Some(target_hwnd) = post_switch {
                        let _ = PostMessageW(target_hwnd, WM_APP_SWITCH_IME, WPARAM(0), LPARAM(0));
                    }
                    if swallow {
                        return LRESULT(1);
                    }
                }
            }
        }
        CallNextHookEx(None, code, wparam, lparam)
    }

    /// RAII controller for the UI-thread `WH_KEYBOARD_LL` hook.
    pub(crate) struct ImeSwitchHook {
        _private: (),
    }

    impl ImeSwitchHook {
        pub(crate) fn new(target_hwnd: HWND, initial: SwitchShortcut) -> Self {
            HOOK_TLS.with(|cell| {
                let mut tls = cell.borrow_mut();
                tls.target_hwnd = target_hwnd;
                tls.recorder_hwnd = HWND::default();
                tls.matcher = HookMatcher::new(initial);
                tls.recorder.reset();
                ensure_hook_sync(&mut tls);
            });
            Self { _private: () }
        }

        pub(crate) fn set_shortcut(&mut self, shortcut: SwitchShortcut) {
            HOOK_TLS.with(|cell| {
                let mut tls = cell.borrow_mut();
                tls.matcher.set_shortcut(shortcut);
                ensure_hook_sync(&mut tls);
            });
        }
    }

    impl Drop for ImeSwitchHook {
        fn drop(&mut self) {
            HOOK_TLS.with(|cell| {
                let mut tls = cell.borrow_mut();
                tls.target_hwnd = HWND::default();
                tls.recorder_hwnd = HWND::default();
                tls.matcher.set_shortcut(SwitchShortcut::Disabled);
                ensure_hook_sync(&mut tls);
            });
        }
    }

    /// Starts or stops shortcut recording on the UI thread.
    ///
    /// While `recorder_hwnd` is `Some(hwnd)`, the hook forwards keystrokes to
    /// `hwnd` via [`WM_APP_RECORDED_SHORTCUT`] instead of triggering an IME switch.
    pub(crate) fn set_shortcut_recorder(recorder_hwnd: Option<HWND>) {
        HOOK_TLS.with(|cell| {
            let mut tls = cell.borrow_mut();
            tls.recorder_hwnd = recorder_hwnd.unwrap_or_default();
            tls.recorder.reset();
            tls.matcher.reset_transient();
            ensure_hook_sync(&mut tls);
        });
    }

    /// RAII STA COM initializer for the UI thread.
    pub(crate) struct ComStaGuard {
        should_uninit: bool,
    }

    impl ComStaGuard {
        pub(crate) fn init() -> Self {
            // SAFETY: Single-threaded apartment COM init matching Win32 UI thread.
            let hr = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
            // RPC_E_CHANGED_MODE (0x80010106) means COM is already initialized on this thread.
            const RPC_E_CHANGED_MODE: HRESULT = HRESULT(0x8001_0106u32 as i32);
            let should_uninit = hr.is_ok() && hr != RPC_E_CHANGED_MODE;
            Self { should_uninit }
        }
    }

    impl Drop for ComStaGuard {
        fn drop(&mut self) {
            if self.should_uninit {
                unsafe {
                    CoUninitialize();
                }
            }
        }
    }

    /// Silent bidirectional Windows TSF profile switcher.
    pub(crate) struct ImeProfileSwitcher {
        last_other: Option<TF_INPUTPROCESSORPROFILE>,
    }

    impl ImeProfileSwitcher {
        pub(crate) fn new() -> Self {
            Self { last_other: None }
        }

        fn is_hallelujah(profile: &TF_INPUTPROCESSORPROFILE) -> bool {
            profile.dwProfileType == TF_PROFILETYPE_INPUTPROCESSOR
                && profile.clsid == HALLELUJAH_CLSID
                && profile.guidProfile == HALLELUJAH_PROFILE_GUID
        }

        fn is_valid_profile(profile: &TF_INPUTPROCESSORPROFILE) -> bool {
            match profile.dwProfileType {
                TF_PROFILETYPE_INPUTPROCESSOR => {
                    profile.clsid != GUID::zeroed() && profile.guidProfile != GUID::zeroed()
                }
                TF_PROFILETYPE_KEYBOARDLAYOUT => {
                    !profile.hkl.is_invalid() && !profile.hkl.0.is_null()
                }
                _ => false,
            }
        }

        fn pick_fallback_other(
            mgr: &ITfInputProcessorProfileMgr,
        ) -> Option<TF_INPUTPROCESSORPROFILE> {
            let enumerator = unsafe { mgr.EnumProfiles(0) }.ok()?;
            let mut zh_cn_tip: Option<TF_INPUTPROCESSORPROFILE> = None;
            let mut zh_any_tip: Option<TF_INPUTPROCESSORPROFILE> = None;
            let mut other_tip: Option<TF_INPUTPROCESSORPROFILE> = None;
            let mut other_kl: Option<TF_INPUTPROCESSORPROFILE> = None;

            let mut buf = [TF_INPUTPROCESSORPROFILE::default(); 8];
            loop {
                let mut fetched: u32 = 0;
                let hr = unsafe { enumerator.Next(&mut buf, &mut fetched) };
                if fetched == 0 {
                    break;
                }
                for p in &buf[..fetched as usize] {
                    if (p.dwFlags & TF_IPP_FLAG_ENABLED) == 0 || Self::is_hallelujah(p) {
                        continue;
                    }
                    if !Self::is_valid_profile(p) {
                        continue;
                    }
                    if p.dwProfileType == TF_PROFILETYPE_INPUTPROCESSOR {
                        if p.langid == ZH_CN_LANGID && zh_cn_tip.is_none() {
                            zh_cn_tip = Some(*p);
                        } else if (p.langid & 0x03FF) == LANG_CHINESE_PRIMARY
                            && zh_any_tip.is_none()
                        {
                            zh_any_tip = Some(*p);
                        } else if other_tip.is_none() {
                            other_tip = Some(*p);
                        }
                    } else if p.dwProfileType == TF_PROFILETYPE_KEYBOARDLAYOUT && other_kl.is_none()
                    {
                        other_kl = Some(*p);
                    }
                }
                if hr.is_err() || fetched < buf.len() as u32 {
                    break;
                }
            }

            zh_cn_tip.or(zh_any_tip).or(other_tip).or(other_kl)
        }

        /// Toggles between Hallelujah English IME and the remembered (or Chinese) IME.
        ///
        /// Returns `true` if a profile activation call succeeded.
        pub(crate) fn toggle(&mut self) -> bool {
            let mgr: ITfInputProcessorProfileMgr = match unsafe {
                CoCreateInstance(&CLSID_TF_InputProcessorProfiles, None, CLSCTX_INPROC_SERVER)
            } {
                Ok(m) => m,
                Err(_) => return false,
            };

            let mut active_profile = TF_INPUTPROCESSORPROFILE::default();
            let active =
                unsafe { mgr.GetActiveProfile(&GUID_TFCAT_TIP_KEYBOARD, &mut active_profile) }
                    .ok()
                    .map(|()| active_profile);
            let flags = TF_IPPMF_FORSESSION | TF_IPPMF_DONTCARECURRENTINPUTLANGUAGE;

            if active.as_ref().is_some_and(Self::is_hallelujah) {
                let target = self
                    .last_other
                    .filter(Self::is_valid_profile)
                    .or_else(|| Self::pick_fallback_other(&mgr));
                let Some(t) = target else {
                    return false;
                };
                if unsafe {
                    mgr.ActivateProfile(
                        t.dwProfileType,
                        t.langid,
                        &t.clsid,
                        &t.guidProfile,
                        t.hkl,
                        flags,
                    )
                }
                .is_ok()
                {
                    return true;
                }
                // Cached profile may have been removed; fall back to fresh enumeration.
                self.last_other = None;
                let Some(fresh) = Self::pick_fallback_other(&mgr) else {
                    return false;
                };
                unsafe {
                    mgr.ActivateProfile(
                        fresh.dwProfileType,
                        fresh.langid,
                        &fresh.clsid,
                        &fresh.guidProfile,
                        fresh.hkl,
                        flags,
                    )
                }
                .is_ok()
            } else {
                if let Some(prev) = active.filter(Self::is_valid_profile) {
                    self.last_other = Some(prev);
                }
                unsafe {
                    mgr.ActivateProfile(
                        TF_PROFILETYPE_INPUTPROCESSOR,
                        HALLELUJAH_LANGID,
                        &HALLELUJAH_CLSID,
                        &HALLELUJAH_PROFILE_GUID,
                        HKL::default(),
                        flags,
                    )
                }
                .is_ok()
            }
        }
    }
}

#[cfg(windows)]
pub(crate) use win::{set_shortcut_recorder, ComStaGuard, ImeProfileSwitcher, ImeSwitchHook};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_shift_capslock_triggers_swallows_and_masks() {
        let mut m = HookMatcher::new(SwitchShortcut::default_shift_caps());

        assert_eq!(m.on_key(VK_LSHIFT, true), HookDecision::Pass);
        assert_eq!(
            m.on_key(SwitchShortcut::VK_CAPITAL, true),
            HookDecision::Trigger {
                swallow: true,
                mask_modifiers: true,
            }
        );
        // Key repeat while still held must be swallowed without double-firing.
        assert_eq!(
            m.on_key(SwitchShortcut::VK_CAPITAL, true),
            HookDecision::Swallow
        );
        assert_eq!(
            m.on_key(SwitchShortcut::VK_CAPITAL, false),
            HookDecision::Swallow
        );
        assert_eq!(m.on_key(VK_LSHIFT, false), HookDecision::Pass);

        // Plain CapsLock without Shift still passes through normally.
        assert_eq!(
            m.on_key(SwitchShortcut::VK_CAPITAL, true),
            HookDecision::Pass
        );
        assert_eq!(
            m.on_key(SwitchShortcut::VK_CAPITAL, false),
            HookDecision::Pass
        );
    }

    #[test]
    fn both_shifts_triggers_once_and_ignores_uppercase_typing() {
        let mut m = HookMatcher::new(SwitchShortcut::BothShifts);

        // Typing uppercase 'A' with LShift does not trigger.
        assert_eq!(m.on_key(VK_LSHIFT, true), HookDecision::Pass);
        assert_eq!(m.on_key(0x41, true), HookDecision::Pass);
        assert_eq!(m.on_key(0x41, false), HookDecision::Pass);
        assert_eq!(m.on_key(VK_RSHIFT, true), HookDecision::Pass);
        assert_eq!(m.on_key(VK_RSHIFT, false), HookDecision::Pass);
        assert_eq!(m.on_key(VK_LSHIFT, false), HookDecision::Pass);

        // Clean LShift + RShift triggers once with modifier mask.
        assert_eq!(m.on_key(VK_LSHIFT, true), HookDecision::Pass);
        assert_eq!(
            m.on_key(VK_RSHIFT, true),
            HookDecision::Trigger {
                swallow: false,
                mask_modifiers: true,
            }
        );
        // Repeat does not re-trigger.
        assert_eq!(m.on_key(VK_RSHIFT, true), HookDecision::Pass);
        assert_eq!(m.on_key(VK_RSHIFT, false), HookDecision::Pass);
        assert_eq!(m.on_key(VK_LSHIFT, false), HookDecision::Pass);
    }

    #[test]
    fn single_key_rshift_and_capslock_behave_cleanly() {
        let mut rshift = HookMatcher::new(SwitchShortcut::SingleKey(SwitchShortcut::VK_RSHIFT));
        // Right Shift + A must not trigger.
        assert_eq!(rshift.on_key(VK_RSHIFT, true), HookDecision::Pass);
        assert_eq!(rshift.on_key(0x41, true), HookDecision::Pass);
        assert_eq!(rshift.on_key(0x41, false), HookDecision::Pass);
        assert_eq!(rshift.on_key(VK_RSHIFT, false), HookDecision::Pass);

        // Solo Right Shift tap triggers on release.
        assert_eq!(rshift.on_key(VK_RSHIFT, true), HookDecision::Pass);
        assert_eq!(
            rshift.on_key(VK_RSHIFT, false),
            HookDecision::Trigger {
                swallow: false,
                mask_modifiers: false,
            }
        );

        let mut caps = HookMatcher::new(SwitchShortcut::SingleKey(SwitchShortcut::VK_CAPITAL));
        assert_eq!(
            caps.on_key(SwitchShortcut::VK_CAPITAL, true),
            HookDecision::Trigger {
                swallow: true,
                mask_modifiers: false,
            }
        );
        assert_eq!(
            caps.on_key(SwitchShortcut::VK_CAPITAL, false),
            HookDecision::Swallow
        );
    }

    #[test]
    fn recorder_captures_chord_both_shifts_single_keys_and_cancel() {
        let mut rec = RecorderMatcher::default();

        // Shift + CapsLock
        assert_eq!(
            rec.on_key(VK_LSHIFT, true),
            RecordDecision::Ignore { swallow: false }
        );
        assert_eq!(
            rec.on_key(SwitchShortcut::VK_CAPITAL, true),
            RecordDecision::Recorded {
                shortcut: SwitchShortcut::default_shift_caps(),
                swallow: true,
            }
        );

        // LShift + RShift
        rec.reset();
        assert_eq!(
            rec.on_key(VK_LSHIFT, true),
            RecordDecision::Ignore { swallow: false }
        );
        assert_eq!(
            rec.on_key(VK_RSHIFT, true),
            RecordDecision::Recorded {
                shortcut: SwitchShortcut::BothShifts,
                swallow: false,
            }
        );

        // Right Alt solo
        rec.reset();
        assert_eq!(
            rec.on_key(VK_RMENU, true),
            RecordDecision::Ignore { swallow: false }
        );
        assert_eq!(
            rec.on_key(VK_RMENU, false),
            RecordDecision::Recorded {
                shortcut: SwitchShortcut::SingleKey(SwitchShortcut::VK_RMENU),
                swallow: false,
            }
        );

        // Esc cancels
        rec.reset();
        assert_eq!(
            rec.on_key(VK_ESCAPE, true),
            RecordDecision::Cancel { swallow: true }
        );

        // Backspace clears to Disabled
        rec.reset();
        assert_eq!(
            rec.on_key(VK_BACK, true),
            RecordDecision::Recorded {
                shortcut: SwitchShortcut::Disabled,
                swallow: true,
            }
        );

        // Ctrl + Shift released without any other key records ModifierChord(CTRL | SHIFT)
        rec.reset();
        assert_eq!(
            rec.on_key(VK_LCONTROL, true),
            RecordDecision::Ignore { swallow: false }
        );
        assert_eq!(
            rec.on_key(VK_LSHIFT, true),
            RecordDecision::Ignore { swallow: false }
        );
        assert_eq!(
            rec.on_key(VK_LSHIFT, false),
            RecordDecision::Recorded {
                shortcut: SwitchShortcut::ModifierChord(
                    ShortcutModifiers::CTRL | ShortcutModifiers::SHIFT
                ),
                swallow: false,
            }
        );

        // Ctrl + Shift + E records Chord(CTRL | SHIFT, 'E') instead of ModifierChord
        rec.reset();
        assert_eq!(
            rec.on_key(VK_LCONTROL, true),
            RecordDecision::Ignore { swallow: false }
        );
        assert_eq!(
            rec.on_key(VK_LSHIFT, true),
            RecordDecision::Ignore { swallow: false }
        );
        assert_eq!(
            rec.on_key(0x45, true),
            RecordDecision::Recorded {
                shortcut: SwitchShortcut::Chord {
                    modifiers: ShortcutModifiers::CTRL | ShortcutModifiers::SHIFT,
                    vk: 0x45,
                },
                swallow: true,
            }
        );
    }

    #[test]
    fn modifier_chord_ctrl_shift_triggers_only_when_no_other_key_pressed() {
        let mut m = HookMatcher::new(SwitchShortcut::ModifierChord(
            ShortcutModifiers::CTRL | ShortcutModifiers::SHIFT,
        ));

        // Ctrl + Shift + C (copy) must NOT trigger.
        assert_eq!(m.on_key(VK_LCONTROL, true), HookDecision::Pass);
        assert_eq!(m.on_key(VK_LSHIFT, true), HookDecision::Pass);
        assert_eq!(m.on_key(0x43, true), HookDecision::Pass);
        assert_eq!(m.on_key(0x43, false), HookDecision::Pass);
        assert_eq!(m.on_key(VK_LSHIFT, false), HookDecision::Pass);
        assert_eq!(m.on_key(VK_LCONTROL, false), HookDecision::Pass);

        // Clean Ctrl + Shift tap triggers once on first modifier release with mask.
        assert_eq!(m.on_key(VK_LCONTROL, true), HookDecision::Pass);
        assert_eq!(m.on_key(VK_LSHIFT, true), HookDecision::Pass);
        assert_eq!(
            m.on_key(VK_LSHIFT, false),
            HookDecision::Trigger {
                swallow: false,
                mask_modifiers: true,
            }
        );
        // Releasing the remaining Ctrl must not double-trigger.
        assert_eq!(m.on_key(VK_LCONTROL, false), HookDecision::Pass);

        // Ctrl + Shift + Alt must NOT trigger a Ctrl + Shift binding.
        assert_eq!(m.on_key(VK_LCONTROL, true), HookDecision::Pass);
        assert_eq!(m.on_key(VK_LSHIFT, true), HookDecision::Pass);
        assert_eq!(m.on_key(VK_LMENU, true), HookDecision::Pass);
        assert_eq!(m.on_key(VK_LMENU, false), HookDecision::Pass);
        assert_eq!(m.on_key(VK_LSHIFT, false), HookDecision::Pass);
        assert_eq!(m.on_key(VK_LCONTROL, false), HookDecision::Pass);
    }
}
