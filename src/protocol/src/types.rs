//! Shared wire types, error definitions, and engine/UI domain models for Protocol v1.
//!
//! Frame layout (Little-Endian):
//! `[u32 payload_len (max 65536)][u8 version=1][u8 msg_type][payload...]`
//!
//! Here `payload_len` is the exact byte length of `[payload...]` (excluding the 6-byte header).
//! Strings inside `payload` are encoded as `[u16 byte_len (LE)][UTF-8 bytes]`.

use std::fmt;
use std::ops::{BitAnd, BitAndAssign, BitOr, BitOrAssign};

/// Wire protocol version.
pub const PROTOCOL_VERSION: u8 = 1;

/// Fixed frame header size: `u32 payload_len` + `u8 version` + `u8 msg_type`.
pub const FRAME_HEADER_LEN: usize = 6;

/// Maximum allowed frame payload length in bytes (excluding the 6-byte header).
pub const MAX_FRAME_PAYLOAD: usize = 65_536;

/// Maximum allowed UTF-8 string length in bytes (`u16::MAX`).
pub const MAX_STRING_LEN: usize = u16::MAX as usize;

/// Named Pipe prefix used for IPC between the TSF DLL thin shell and backend server.
pub const IPC_PIPE_PREFIX: &str = r"\\.\pipe\HallelujahIME-Win-";

/// Default client IPC timeout in milliseconds before fail-open passthrough.
pub const IPC_DEFAULT_TIMEOUT_MS: u32 = 20;

/// Format the per-session Named Pipe path for the given Windows session ID.
pub fn session_pipe_path(session_id: u32) -> String {
    format!("{IPC_PIPE_PREFIX}{session_id}")
}

/// Wire message type tags (Protocol v1).
pub mod msg_type {
    pub const SESSION_ACTIVATE: u8 = 0x01;
    pub const SESSION_DEACTIVATE: u8 = 0x02;
    pub const KEY_EVENT: u8 = 0x03;
    pub const CARET_UPDATE: u8 = 0x04;
    pub const FOCUS_LOST: u8 = 0x05;
    pub const PING: u8 = 0x06;
    pub const TAKE_CLICK: u8 = 0x07;

    pub const ACK: u8 = 0x81;
    pub const KEY_RESPONSE: u8 = 0x82;
    pub const PONG: u8 = 0x83;
    pub const ERROR: u8 = 0xFF;
}

/// Modifier key bitflags carried in [`PipeRequest::KeyEvent`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct KeyModifiers(pub u8);

impl KeyModifiers {
    pub const NONE: Self = Self(0);
    pub const SHIFT: Self = Self(1 << 0);
    pub const CTRL: Self = Self(1 << 1);
    pub const ALT: Self = Self(1 << 2);
    pub const CAPS: Self = Self(1 << 3);
    pub const WIN: Self = Self(1 << 4);
    pub const ALL_KNOWN: Self = Self(0b0001_1111);

    /// Raw bit representation.
    pub const fn bits(self) -> u8 {
        self.0
    }

    /// Construct from raw bits, truncating unknown upper bits.
    pub const fn from_bits_truncate(bits: u8) -> Self {
        Self(bits & Self::ALL_KNOWN.0)
    }

    /// Construct from raw bits without modification.
    pub const fn from_bits_raw(bits: u8) -> Self {
        Self(bits)
    }

    /// Returns `true` if no modifier flags are set.
    pub const fn is_empty(self) -> bool {
        self.0 == 0
    }

    /// Returns `true` if all bits in `other` are set in `self`.
    pub const fn contains(self, other: Self) -> bool {
        (self.0 & other.0) == other.0
    }

    pub const fn shift(self) -> bool {
        self.contains(Self::SHIFT)
    }

    pub const fn ctrl(self) -> bool {
        self.contains(Self::CTRL)
    }

    pub const fn alt(self) -> bool {
        self.contains(Self::ALT)
    }

    pub const fn caps(self) -> bool {
        self.contains(Self::CAPS)
    }

    pub const fn win(self) -> bool {
        self.contains(Self::WIN)
    }
}

impl BitOr for KeyModifiers {
    type Output = Self;

    fn bitor(self, rhs: Self) -> Self::Output {
        Self(self.0 | rhs.0)
    }
}

impl BitOrAssign for KeyModifiers {
    fn bitor_assign(&mut self, rhs: Self) {
        self.0 |= rhs.0;
    }
}

impl BitAnd for KeyModifiers {
    type Output = Self;

    fn bitand(self, rhs: Self) -> Self::Output {
        Self(self.0 & rhs.0)
    }
}

impl BitAndAssign for KeyModifiers {
    fn bitand_assign(&mut self, rhs: Self) {
        self.0 &= rhs.0;
    }
}

/// Action the TSF shell should perform after sending a key event to the server.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[repr(u8)]
pub enum KeyAction {
    #[default]
    PassThrough = 0,
    UpdateComposition = 1,
    Commit = 2,
    Clear = 3,
    ConsumedNoChange = 4,
}

impl KeyAction {
    pub const fn as_u8(self) -> u8 {
        self as u8
    }

    pub const fn try_from_u8(value: u8) -> Option<Self> {
        match value {
            0 => Some(Self::PassThrough),
            1 => Some(Self::UpdateComposition),
            2 => Some(Self::Commit),
            3 => Some(Self::Clear),
            4 => Some(Self::ConsumedNoChange),
            _ => None,
        }
    }
}

/// Screen-space caret bounding rectangle and monitor DPI.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct CaretRect {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
    pub dpi: u32,
}

impl CaretRect {
    pub const fn new(left: i32, top: i32, right: i32, bottom: i32, dpi: u32) -> Self {
        Self {
            left,
            top,
            right,
            bottom,
            dpi,
        }
    }

    pub const fn width(&self) -> i32 {
        self.right.saturating_sub(self.left)
    }

    pub const fn height(&self) -> i32 {
        self.bottom.saturating_sub(self.top)
    }
}

/// IPC request messages sent from TSF shell to backend server.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PipeRequest {
    SessionActivate {
        session_id: u32,
        pid: u32,
        process_name: String,
    },
    SessionDeactivate {
        session_id: u32,
    },
    KeyEvent {
        session_id: u32,
        vk: u16,
        scan_code: u16,
        unicode_char: u32,
        modifiers: KeyModifiers,
        is_key_down: bool,
    },
    CaretUpdate {
        session_id: u32,
        left: i32,
        top: i32,
        right: i32,
        bottom: i32,
        dpi: u32,
        hwnd: u64,
    },
    FocusLost {
        session_id: u32,
    },
    TakeClick {
        session_id: u32,
        revision: u64,
    },
    Ping {
        seq: u32,
    },
}

impl PipeRequest {
    /// Returns the wire message type tag for this request.
    pub const fn msg_type(&self) -> u8 {
        match self {
            Self::SessionActivate { .. } => msg_type::SESSION_ACTIVATE,
            Self::SessionDeactivate { .. } => msg_type::SESSION_DEACTIVATE,
            Self::KeyEvent { .. } => msg_type::KEY_EVENT,
            Self::CaretUpdate { .. } => msg_type::CARET_UPDATE,
            Self::FocusLost { .. } => msg_type::FOCUS_LOST,
            Self::TakeClick { .. } => msg_type::TAKE_CLICK,
            Self::Ping { .. } => msg_type::PING,
        }
    }

    /// Helper to extract a [`CaretRect`] when this request is [`PipeRequest::CaretUpdate`].
    pub const fn caret_rect(&self) -> Option<CaretRect> {
        match self {
            Self::CaretUpdate {
                left,
                top,
                right,
                bottom,
                dpi,
                ..
            } => Some(CaretRect::new(*left, *top, *right, *bottom, *dpi)),
            _ => None,
        }
    }
}

/// IPC response messages sent from backend server to TSF shell.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PipeResponse {
    Ack,
    KeyResponse {
        action: KeyAction,
        text: String,
        cursor_pos: u16,
        show_candidates: bool,
    },
    Pong {
        seq: u32,
    },
    Error {
        code: u16,
        message: String,
    },
}

impl PipeResponse {
    /// Returns the wire message type tag for this response.
    pub const fn msg_type(&self) -> u8 {
        match self {
            Self::Ack => msg_type::ACK,
            Self::KeyResponse { .. } => msg_type::KEY_RESPONSE,
            Self::Pong { .. } => msg_type::PONG,
            Self::Error { .. } => msg_type::ERROR,
        }
    }
}

/// Origin category for a candidate word produced by the offline engine.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum CandidateSource {
    Exact,
    #[default]
    Prefix,
    SpellCheck,
    Phonex,
    Pinyin,
    TextExpander,
    UserHistory,
    Academic,
}

/// A single candidate entry shared between engine and UI.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CandidateItem {
    pub word: String,
    pub source: CandidateSource,
    pub frequency: u64,
}

impl CandidateItem {
    pub fn new(word: impl Into<String>, source: CandidateSource, frequency: u64) -> Self {
        Self {
            word: word.into(),
            source,
            frequency,
        }
    }
}

/// Highlighted candidate annotation (phonetic transcription + Chinese glosses).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct WordAnnotation {
    pub ipa: String,
    pub translations: Vec<String>,
}

/// Modifier flags for a customizable IME switch shortcut chord.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct ShortcutModifiers(pub u8);

impl ShortcutModifiers {
    pub const NONE: Self = Self(0);
    pub const SHIFT: Self = Self(1 << 0);
    pub const CTRL: Self = Self(1 << 1);
    pub const ALT: Self = Self(1 << 2);

    pub const fn bits(self) -> u8 {
        self.0
    }

    pub const fn is_empty(self) -> bool {
        self.0 == 0
    }

    pub const fn contains(self, other: Self) -> bool {
        (self.0 & other.0) == other.0
    }

    pub const fn shift(self) -> bool {
        self.contains(Self::SHIFT)
    }

    pub const fn ctrl(self) -> bool {
        self.contains(Self::CTRL)
    }

    pub const fn alt(self) -> bool {
        self.contains(Self::ALT)
    }

    pub const fn count(self) -> u32 {
        (self.0 & 0b0000_0111).count_ones()
    }
}

impl BitOr for ShortcutModifiers {
    type Output = Self;

    fn bitor(self, rhs: Self) -> Self::Output {
        Self(self.0 | rhs.0)
    }
}

impl BitOrAssign for ShortcutModifiers {
    fn bitor_assign(&mut self, rhs: Self) {
        self.0 |= rhs.0;
    }
}

/// Customizable global shortcut that toggles between Hallelujah English IME and
/// the user's Chinese (or previously active) IME without showing the Win+Space flyout.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SwitchShortcut {
    /// Shortcut disabled.
    Disabled,
    /// Press Left Shift and Right Shift simultaneously.
    BothShifts,
    /// Two or more distinct modifiers pressed and released together without
    /// pressing any other key (e.g. `Ctrl + Shift`, `Alt + Shift`, `Ctrl + Alt`).
    ModifierChord(ShortcutModifiers),
    /// Single non-typing key (`VK_CAPITAL`, `VK_RMENU`, or `VK_RSHIFT`).
    SingleKey(u16),
    /// One or more modifiers combined with a non-modifier trigger key.
    Chord {
        modifiers: ShortcutModifiers,
        vk: u16,
    },
}

impl SwitchShortcut {
    pub const VK_TAB: u16 = 0x09;
    pub const VK_CAPITAL: u16 = 0x14;
    pub const VK_SPACE: u16 = 0x20;
    pub const VK_RSHIFT: u16 = 0xA1;
    pub const VK_RMENU: u16 = 0xA5;

    /// Default shortcut: `Shift + CapsLock`.
    pub const fn default_shift_caps() -> Self {
        Self::Chord {
            modifiers: ShortcutModifiers::SHIFT,
            vk: Self::VK_CAPITAL,
        }
    }

    /// Returns `true` if `vk` is permitted as a standalone single-key toggle.
    pub const fn is_allowed_single_key(vk: u16) -> bool {
        matches!(vk, Self::VK_CAPITAL | Self::VK_RMENU | Self::VK_RSHIFT)
    }

    /// Returns `true` if `vk` is permitted as the trigger key of a modifier chord.
    pub const fn is_allowed_chord_vk(vk: u16) -> bool {
        matches!(
            vk,
            Self::VK_TAB
                | Self::VK_CAPITAL
                | Self::VK_SPACE
                | 0x30..=0x39
                | 0x41..=0x5A
                | 0x70..=0x7B
                | 0xBA..=0xC0
                | 0xDB..=0xDF
        )
    }

    /// Human-readable label shown in the Fluent Preferences UI.
    pub fn display_label(self) -> String {
        match self {
            Self::Disabled => "Off".to_owned(),
            Self::BothShifts => "LShift + RShift".to_owned(),
            Self::ModifierChord(modifiers) => {
                let mut parts: Vec<&str> = Vec::with_capacity(3);
                if modifiers.ctrl() {
                    parts.push("Ctrl");
                }
                if modifiers.alt() {
                    parts.push("Alt");
                }
                if modifiers.shift() {
                    parts.push("Shift");
                }
                if parts.len() < 2 {
                    "Off".to_owned()
                } else {
                    parts.join(" + ")
                }
            }
            Self::SingleKey(vk) => Self::vk_display_name(vk).unwrap_or("Unknown").to_owned(),
            Self::Chord { modifiers, vk } => {
                let mut parts: Vec<&str> = Vec::with_capacity(4);
                if modifiers.ctrl() {
                    parts.push("Ctrl");
                }
                if modifiers.alt() {
                    parts.push("Alt");
                }
                if modifiers.shift() {
                    parts.push("Shift");
                }
                if let Some(key) = Self::vk_display_name(vk) {
                    parts.push(key);
                }
                if parts.is_empty() {
                    "Off".to_owned()
                } else {
                    parts.join(" + ")
                }
            }
        }
    }

    /// Stable ASCII representation persisted in `settings.ini`.
    pub fn to_ini_value(self) -> String {
        match self {
            Self::Disabled => "off".to_owned(),
            Self::BothShifts => "both_shifts".to_owned(),
            Self::ModifierChord(modifiers) => {
                if modifiers.count() < 2 {
                    return "off".to_owned();
                }
                let mut parts: Vec<&str> = Vec::with_capacity(3);
                if modifiers.ctrl() {
                    parts.push("ctrl");
                }
                if modifiers.alt() {
                    parts.push("alt");
                }
                if modifiers.shift() {
                    parts.push("shift");
                }
                parts.join("+")
            }
            Self::SingleKey(vk) => Self::vk_ini_name(vk).unwrap_or("off").to_owned(),
            Self::Chord { modifiers, vk } => {
                let Some(key) = Self::vk_ini_name(vk) else {
                    return "off".to_owned();
                };
                if modifiers.is_empty() {
                    return "off".to_owned();
                }
                let mut parts: Vec<&str> = Vec::with_capacity(4);
                if modifiers.ctrl() {
                    parts.push("ctrl");
                }
                if modifiers.alt() {
                    parts.push("alt");
                }
                if modifiers.shift() {
                    parts.push("shift");
                }
                parts.push(key);
                parts.join("+")
            }
        }
    }

    /// Parses a persisted `settings.ini` value into a [`SwitchShortcut`].
    pub fn parse_ini(raw: &str) -> Option<Self> {
        let trimmed = raw.trim().to_ascii_lowercase();
        match trimmed.as_str() {
            "" | "off" | "none" | "disabled" => return Some(Self::Disabled),
            "both_shifts" | "lshift+rshift" | "rshift+lshift" => return Some(Self::BothShifts),
            "capslock" | "caps" => return Some(Self::SingleKey(Self::VK_CAPITAL)),
            "ralt" | "right_alt" | "rightalt" => return Some(Self::SingleKey(Self::VK_RMENU)),
            "rshift" | "right_shift" | "rightshift" => {
                return Some(Self::SingleKey(Self::VK_RSHIFT));
            }
            _ => {}
        }

        let mut modifiers = ShortcutModifiers::NONE;
        let mut trigger_vk: Option<u16> = None;
        for token in trimmed.split('+').map(str::trim).filter(|t| !t.is_empty()) {
            match token {
                "ctrl" | "control" => modifiers |= ShortcutModifiers::CTRL,
                "alt" => modifiers |= ShortcutModifiers::ALT,
                "shift" => modifiers |= ShortcutModifiers::SHIFT,
                other => {
                    if trigger_vk.is_some() {
                        return None;
                    }
                    let vk = Self::vk_from_ini_name(other)?;
                    if !Self::is_allowed_chord_vk(vk) {
                        return None;
                    }
                    trigger_vk = Some(vk);
                }
            }
        }

        match trigger_vk {
            Some(vk) if !modifiers.is_empty() => Some(Self::Chord { modifiers, vk }),
            None if modifiers.count() >= 2 => Some(Self::ModifierChord(modifiers)),
            _ => None,
        }
    }

    pub fn vk_display_name(vk: u16) -> Option<&'static str> {
        match vk {
            Self::VK_TAB => Some("Tab"),
            Self::VK_CAPITAL => Some("CapsLock"),
            Self::VK_SPACE => Some("Space"),
            Self::VK_RSHIFT => Some("Right Shift"),
            Self::VK_RMENU => Some("Right Alt"),
            0x30 => Some("0"),
            0x31 => Some("1"),
            0x32 => Some("2"),
            0x33 => Some("3"),
            0x34 => Some("4"),
            0x35 => Some("5"),
            0x36 => Some("6"),
            0x37 => Some("7"),
            0x38 => Some("8"),
            0x39 => Some("9"),
            0x41 => Some("A"),
            0x42 => Some("B"),
            0x43 => Some("C"),
            0x44 => Some("D"),
            0x45 => Some("E"),
            0x46 => Some("F"),
            0x47 => Some("G"),
            0x48 => Some("H"),
            0x49 => Some("I"),
            0x4A => Some("J"),
            0x4B => Some("K"),
            0x4C => Some("L"),
            0x4D => Some("M"),
            0x4E => Some("N"),
            0x4F => Some("O"),
            0x50 => Some("P"),
            0x51 => Some("Q"),
            0x52 => Some("R"),
            0x53 => Some("S"),
            0x54 => Some("T"),
            0x55 => Some("U"),
            0x56 => Some("V"),
            0x57 => Some("W"),
            0x58 => Some("X"),
            0x59 => Some("Y"),
            0x5A => Some("Z"),
            0x70 => Some("F1"),
            0x71 => Some("F2"),
            0x72 => Some("F3"),
            0x73 => Some("F4"),
            0x74 => Some("F5"),
            0x75 => Some("F6"),
            0x76 => Some("F7"),
            0x77 => Some("F8"),
            0x78 => Some("F9"),
            0x79 => Some("F10"),
            0x7A => Some("F11"),
            0x7B => Some("F12"),
            0xBA => Some(";"),
            0xBB => Some("="),
            0xBC => Some(","),
            0xBD => Some("-"),
            0xBE => Some("."),
            0xBF => Some("/"),
            0xC0 => Some("`"),
            0xDB => Some("["),
            0xDC => Some("\\"),
            0xDD => Some("]"),
            0xDE => Some("'"),
            _ => None,
        }
    }

    pub fn vk_ini_name(vk: u16) -> Option<&'static str> {
        match vk {
            Self::VK_TAB => Some("tab"),
            Self::VK_CAPITAL => Some("capslock"),
            Self::VK_SPACE => Some("space"),
            Self::VK_RSHIFT => Some("rshift"),
            Self::VK_RMENU => Some("ralt"),
            0x30 => Some("0"),
            0x31 => Some("1"),
            0x32 => Some("2"),
            0x33 => Some("3"),
            0x34 => Some("4"),
            0x35 => Some("5"),
            0x36 => Some("6"),
            0x37 => Some("7"),
            0x38 => Some("8"),
            0x39 => Some("9"),
            0x41 => Some("a"),
            0x42 => Some("b"),
            0x43 => Some("c"),
            0x44 => Some("d"),
            0x45 => Some("e"),
            0x46 => Some("f"),
            0x47 => Some("g"),
            0x48 => Some("h"),
            0x49 => Some("i"),
            0x4A => Some("j"),
            0x4B => Some("k"),
            0x4C => Some("l"),
            0x4D => Some("m"),
            0x4E => Some("n"),
            0x4F => Some("o"),
            0x50 => Some("p"),
            0x51 => Some("q"),
            0x52 => Some("r"),
            0x53 => Some("s"),
            0x54 => Some("t"),
            0x55 => Some("u"),
            0x56 => Some("v"),
            0x57 => Some("w"),
            0x58 => Some("x"),
            0x59 => Some("y"),
            0x5A => Some("z"),
            0x70 => Some("f1"),
            0x71 => Some("f2"),
            0x72 => Some("f3"),
            0x73 => Some("f4"),
            0x74 => Some("f5"),
            0x75 => Some("f6"),
            0x76 => Some("f7"),
            0x77 => Some("f8"),
            0x78 => Some("f9"),
            0x79 => Some("f10"),
            0x7A => Some("f11"),
            0x7B => Some("f12"),
            0xBA => Some("semicolon"),
            0xBB => Some("equals"),
            0xBC => Some("comma"),
            0xBD => Some("minus"),
            0xBE => Some("period"),
            0xBF => Some("slash"),
            0xC0 => Some("backtick"),
            0xDB => Some("lbracket"),
            0xDC => Some("backslash"),
            0xDD => Some("rbracket"),
            0xDE => Some("quote"),
            _ => None,
        }
    }

    fn vk_from_ini_name(name: &str) -> Option<u16> {
        match name {
            "tab" => Some(Self::VK_TAB),
            "capslock" | "caps" => Some(Self::VK_CAPITAL),
            "space" => Some(Self::VK_SPACE),
            "0" => Some(0x30),
            "1" => Some(0x31),
            "2" => Some(0x32),
            "3" => Some(0x33),
            "4" => Some(0x34),
            "5" => Some(0x35),
            "6" => Some(0x36),
            "7" => Some(0x37),
            "8" => Some(0x38),
            "9" => Some(0x39),
            "a" => Some(0x41),
            "b" => Some(0x42),
            "c" => Some(0x43),
            "d" => Some(0x44),
            "e" => Some(0x45),
            "f" => Some(0x46),
            "g" => Some(0x47),
            "h" => Some(0x48),
            "i" => Some(0x49),
            "j" => Some(0x4A),
            "k" => Some(0x4B),
            "l" => Some(0x4C),
            "m" => Some(0x4D),
            "n" => Some(0x4E),
            "o" => Some(0x4F),
            "p" => Some(0x50),
            "q" => Some(0x51),
            "r" => Some(0x52),
            "s" => Some(0x53),
            "t" => Some(0x54),
            "u" => Some(0x55),
            "v" => Some(0x56),
            "w" => Some(0x57),
            "x" => Some(0x58),
            "y" => Some(0x59),
            "z" => Some(0x5A),
            "f1" => Some(0x70),
            "f2" => Some(0x71),
            "f3" => Some(0x72),
            "f4" => Some(0x73),
            "f5" => Some(0x74),
            "f6" => Some(0x75),
            "f7" => Some(0x76),
            "f8" => Some(0x77),
            "f9" => Some(0x78),
            "f10" => Some(0x79),
            "f11" => Some(0x7A),
            "f12" => Some(0x7B),
            "semicolon" | ";" => Some(0xBA),
            "equals" | "=" => Some(0xBB),
            "comma" | "," => Some(0xBC),
            "minus" | "-" => Some(0xBD),
            "period" | "." => Some(0xBE),
            "slash" | "/" => Some(0xBF),
            "backtick" | "`" | "grave" => Some(0xC0),
            "lbracket" | "[" => Some(0xDB),
            "backslash" | "\\" => Some(0xDC),
            "rbracket" | "]" => Some(0xDD),
            "quote" | "'" => Some(0xDE),
            _ => None,
        }
    }
}

impl Default for SwitchShortcut {
    fn default() -> Self {
        Self::default_shift_caps()
    }
}

/// Desktop preferences shared inside the Rust process. Never serialized over TSF IPC.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SessionConfig {
    pub vertical: bool,
    pub highlight_completion: bool,
    pub commit_word_with_space: bool,
    pub show_annotation: bool,
    pub pinyin: bool,
    pub raw_position: usize,
    pub grid_columns: usize,
    pub switch_shortcut: SwitchShortcut,
}

impl Default for SessionConfig {
    fn default() -> Self {
        Self {
            vertical: false,
            highlight_completion: true,
            commit_word_with_space: true,
            show_annotation: true,
            pinyin: true,
            raw_position: 1,
            grid_columns: 7,
            switch_shortcut: SwitchShortcut::default(),
        }
    }
}

pub const LIST_PAGE_SIZE: usize = 8;

/// Complete immutable snapshot of candidate panel UI state produced by the engine session.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct PanelSnapshot {
    pub vertical: bool,
    /// Empty when completion emphasis is disabled. Preedit can be a different word.
    pub typed_prefix: String,
    /// Relative to the start of the current list page.
    pub page_annotations: Vec<Option<WordAnnotation>>,
    /// Assigned by the server for routing UI events. Zero is an unbound preview.
    pub revision: u64,
    pub preedit: String,
    pub candidates: Vec<CandidateItem>,
    pub active_index: usize,
    pub grid_columns: usize,
    pub grid_expanded: bool,
    pub visible_row_offset: usize,
    pub active_annotation: Option<WordAnnotation>,
}

/// Errors returned by protocol encoding, decoding, and Named Pipe transport.
#[derive(Debug)]
pub enum ProtocolError {
    FrameTooShort {
        actual: usize,
        expected_min: usize,
    },
    PayloadTooLarge {
        len: usize,
        max: usize,
    },
    LengthMismatch {
        declared: usize,
        actual: usize,
    },
    UnsupportedVersion(u8),
    UnknownMessageType(u8),
    UnexpectedMessageType {
        expected_kind: &'static str,
        got: u8,
    },
    TruncatedPayload {
        field: &'static str,
    },
    TrailingBytes(usize),
    StringTooLong {
        len: usize,
        max: usize,
    },
    InvalidUtf8,
    InvalidKeyAction(u8),
    InvalidBool {
        field: &'static str,
        value: u8,
    },
    InvalidPipeName,
    Timeout,
    SecurityDescriptor(String),
    Io(std::io::Error),
}

impl fmt::Display for ProtocolError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::FrameTooShort {
                actual,
                expected_min,
            } => write!(
                f,
                "frame too short: got {actual} bytes, expected at least {expected_min}"
            ),
            Self::PayloadTooLarge { len, max } => {
                write!(f, "frame payload too large: {len} bytes (max {max})")
            }
            Self::LengthMismatch { declared, actual } => write!(
                f,
                "frame length mismatch: declared payload {declared} bytes, got {actual}"
            ),
            Self::UnsupportedVersion(v) => write!(f, "unsupported protocol version: {v}"),
            Self::UnknownMessageType(t) => write!(f, "unknown message type: 0x{t:02X}"),
            Self::UnexpectedMessageType { expected_kind, got } => {
                write!(
                    f,
                    "unexpected message type for {expected_kind}: 0x{got:02X}"
                )
            }
            Self::TruncatedPayload { field } => {
                write!(f, "truncated payload while reading field '{field}'")
            }
            Self::TrailingBytes(n) => write!(f, "unexpected trailing payload bytes: {n}"),
            Self::StringTooLong { len, max } => {
                write!(f, "string too long: {len} bytes (max {max})")
            }
            Self::InvalidUtf8 => f.write_str("invalid UTF-8 string in payload"),
            Self::InvalidKeyAction(v) => write!(f, "invalid KeyAction discriminant: {v}"),
            Self::InvalidBool { field, value } => {
                write!(f, "invalid boolean byte {value} for field '{field}'")
            }
            Self::InvalidPipeName => f.write_str("invalid Named Pipe name"),
            Self::Timeout => f.write_str("Named Pipe operation timed out"),
            Self::SecurityDescriptor(msg) => write!(f, "security descriptor error: {msg}"),
            Self::Io(err) => write!(f, "I/O error: {err}"),
        }
    }
}

impl std::error::Error for ProtocolError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(err) => Some(err),
            _ => None,
        }
    }
}

impl From<std::io::Error> for ProtocolError {
    fn from(value: std::io::Error) -> Self {
        Self::Io(value)
    }
}
