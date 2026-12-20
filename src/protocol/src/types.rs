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
