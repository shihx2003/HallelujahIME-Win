//! English typing session state machine.
//!
//! Pure, UI-independent state machine consuming `hallelujah_protocol::PipeRequest::KeyEvent`
//! (or [`KeyInput`]) and returning a [`SessionOutput`] containing the TSF
//! [`KeyAction`], resulting text, cursor position, and a [`PanelSnapshot`].
//!
//! Mirrors `tools/hallelujahIM-master/src/InputController.mm` English mode:
//! - ASCII letters append to the raw buffer and refresh candidates;
//! - Backspace pops the last character (clears composition when empty);
//! - Escape cancels composition and clears inline text;
//! - Space commits the highlighted candidate (with optional trailing space,
//!   suppressed when the candidate starts with a digit or ends with `'`);
//! - Enter commits the highlighted candidate without a trailing space;
//! - Digits `1..=9` commit the candidate at that column in the active row
//!   (with optional trailing space);
//! - Punctuation commits the highlighted candidate plus the punctuation char;
//! - Arrow keys navigate the grid candidate panel (`Down` expands first, `Up`
//!   at row 0 collapses, `Left`/`Right` wrap within active row);
//! - `Ctrl+\`` toggles `[IPA]` / Chinese annotation visibility;
//! - Other `Ctrl`/`Alt`/`Win` chords pass straight through untouched.

use hallelujah_protocol::{CandidateItem, KeyAction, KeyModifiers, PanelSnapshot, WordAnnotation};

use crate::grid_state::{GridState, DEFAULT_COLUMNS};

/// Virtual-key codes (Win32 `VK_*`) understood by the English session.
pub mod vk {
    pub const BACK: u16 = 0x08;
    pub const RETURN: u16 = 0x0D;
    pub const ESCAPE: u16 = 0x1B;
    pub const SPACE: u16 = 0x20;
    pub const PAGE_UP: u16 = 0x21;
    pub const PAGE_DOWN: u16 = 0x22;
    pub const LEFT: u16 = 0x25;
    pub const UP: u16 = 0x26;
    pub const RIGHT: u16 = 0x27;
    pub const DOWN: u16 = 0x28;
    /// ``VK_OEM_3`` (`\`` / `~` on US keyboards).
    pub const OEM_3: u16 = 0xC0;
}

/// Source of candidate lists and on-demand annotations for [`InputSession`].
pub trait CandidateProvider {
    /// Returns the ordered candidate list for `input`.
    fn candidates(&self, input: &str) -> Vec<CandidateItem>;
    /// Returns `[IPA]` + Chinese glosses for `word`, if any.
    fn annotation(&self, word: &str) -> Option<WordAnnotation>;
}

/// Keystroke input delivered to [`InputSession::handle_key`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KeyInput {
    pub vk: u16,
    pub unicode_char: u32,
    pub modifiers: KeyModifiers,
    pub is_key_down: bool,
}

impl KeyInput {
    /// Convenience constructor for a key-down event with no modifiers.
    pub fn key_down(vk: u16, ch: Option<char>) -> Self {
        Self {
            vk,
            unicode_char: ch.map_or(0, u32::from),
            modifiers: KeyModifiers::NONE,
            is_key_down: true,
        }
    }

    /// Convenience constructor for an ASCII character key-down event.
    pub fn letter(ch: char) -> Self {
        Self {
            vk: u16::from(ch.to_ascii_uppercase() as u8),
            unicode_char: u32::from(ch),
            modifiers: if ch.is_ascii_uppercase() {
                KeyModifiers::SHIFT
            } else {
                KeyModifiers::NONE
            },
            is_key_down: true,
        }
    }

    fn as_char(self) -> Option<char> {
        (self.unicode_char != 0)
            .then(|| char::from_u32(self.unicode_char))
            .flatten()
    }
}

/// Result of processing a single keystroke.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionOutput {
    pub action: KeyAction,
    pub text: String,
    /// Cursor position in UTF-16 code units (or chars for ASCII preedit).
    pub cursor_pos: u16,
    pub show_candidates: bool,
    pub snapshot: PanelSnapshot,
}

impl SessionOutput {
    fn pass_through(snapshot: PanelSnapshot) -> Self {
        Self {
            action: KeyAction::PassThrough,
            text: String::new(),
            cursor_pos: 0,
            show_candidates: !snapshot.candidates.is_empty(),
            snapshot,
        }
    }

    fn clear() -> Self {
        Self {
            action: KeyAction::Clear,
            text: String::new(),
            cursor_pos: 0,
            show_candidates: false,
            snapshot: PanelSnapshot::default(),
        }
    }

    fn commit(text: String) -> Self {
        let cursor_pos = text.encode_utf16().count().min(u16::MAX as usize) as u16;
        Self {
            action: KeyAction::Commit,
            text,
            cursor_pos,
            show_candidates: false,
            snapshot: PanelSnapshot::default(),
        }
    }

    fn update_composition(snapshot: PanelSnapshot) -> Self {
        let text = snapshot.preedit.clone();
        let cursor_pos = text.encode_utf16().count().min(u16::MAX as usize) as u16;
        let show_candidates = !snapshot.candidates.is_empty();
        Self {
            action: KeyAction::UpdateComposition,
            text,
            cursor_pos,
            show_candidates,
            snapshot,
        }
    }

    fn consumed_no_change(snapshot: PanelSnapshot) -> Self {
        let show_candidates = !snapshot.candidates.is_empty();
        Self {
            action: KeyAction::ConsumedNoChange,
            text: snapshot.preedit.clone(),
            cursor_pos: snapshot
                .preedit
                .encode_utf16()
                .count()
                .min(u16::MAX as usize) as u16,
            show_candidates,
            snapshot,
        }
    }
}

/// Configurable behaviour flags for [`InputSession`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SessionConfig {
    /// Append a trailing space when committing with `Space` or digit `1..=9`.
    pub commit_word_with_space: bool,
    /// Fetch and expose `[IPA]` + Chinese gloss for the active candidate.
    pub show_annotation: bool,
    /// Grid panel columns (clamped to `5..=9`, default `7`).
    pub grid_columns: usize,
}

impl Default for SessionConfig {
    fn default() -> Self {
        Self {
            commit_word_with_space: true,
            show_annotation: true,
            grid_columns: DEFAULT_COLUMNS,
        }
    }
}

/// Per-focus English composition state machine.
#[derive(Debug, Clone)]
pub struct InputSession {
    config: SessionConfig,
    raw_buffer: String,
    candidates: Vec<CandidateItem>,
    grid: GridState,
    active_annotation: Option<WordAnnotation>,
}

impl Default for InputSession {
    fn default() -> Self {
        Self::new(SessionConfig::default())
    }
}

impl InputSession {
    /// Creates a new idle session with `config`.
    pub fn new(config: SessionConfig) -> Self {
        Self {
            grid: GridState::new(0, config.grid_columns),
            config,
            raw_buffer: String::new(),
            candidates: Vec::new(),
            active_annotation: None,
        }
    }

    /// Returns the raw typed buffer.
    pub fn raw_buffer(&self) -> &str {
        &self.raw_buffer
    }

    /// Returns whether a composition is currently active.
    pub fn is_composing(&self) -> bool {
        !self.raw_buffer.is_empty()
    }

    /// Returns whether annotation display is enabled.
    pub fn show_annotation(&self) -> bool {
        self.config.show_annotation
    }

    /// Returns whether trailing space on commit is enabled.
    pub fn commit_word_with_space(&self) -> bool {
        self.config.commit_word_with_space
    }

    /// Updates grid column count (clamped to `5..=9`) for future snapshots.
    pub fn set_grid_columns(&mut self, columns: usize) {
        self.config.grid_columns = columns.clamp(
            crate::grid_state::MIN_COLUMNS,
            crate::grid_state::MAX_COLUMNS,
        );
        self.grid = GridState::new(self.candidates.len(), self.config.grid_columns);
    }

    /// Returns the active candidate word, falling back to `raw_buffer`.
    pub fn active_word(&self) -> &str {
        self.candidates
            .get(self.grid.selected_index())
            .map(|item| item.word.as_str())
            .unwrap_or(self.raw_buffer.as_str())
    }

    /// Builds an immutable [`PanelSnapshot`] reflecting current state.
    pub fn snapshot(&self) -> PanelSnapshot {
        if self.raw_buffer.is_empty() {
            return PanelSnapshot {
                grid_columns: self.grid.columns(),
                ..PanelSnapshot::default()
            };
        }
        PanelSnapshot {
            revision: 0,
            preedit: self.active_word().to_owned(),
            candidates: self.candidates.clone(),
            active_index: self.grid.selected_index(),
            grid_columns: self.grid.columns(),
            grid_expanded: self.grid.is_expanded(),
            visible_row_offset: self.grid.visible_row_offset(),
            active_annotation: if self.config.show_annotation {
                self.active_annotation.clone()
            } else {
                None
            },
        }
    }

    /// Clears all composing state (e.g. on focus loss or session deactivation).
    pub fn reset(&mut self) {
        self.raw_buffer.clear();
        self.candidates.clear();
        self.grid.reset(0);
        self.active_annotation = None;
    }

    /// Processes a single key event against `provider`.
    pub fn handle_key<P: CandidateProvider>(
        &mut self,
        provider: &P,
        key: KeyInput,
    ) -> SessionOutput {
        if !key.is_key_down {
            return SessionOutput::pass_through(self.snapshot());
        }

        // Ctrl+` toggles [IPA]/Chinese annotation visibility.
        if key.modifiers.ctrl()
            && !key.modifiers.alt()
            && !key.modifiers.win()
            && (key.vk == vk::OEM_3 || key.as_char() == Some('`'))
        {
            self.config.show_annotation = !self.config.show_annotation;
            if self.is_composing() {
                self.refresh_annotation(provider);
                return SessionOutput::consumed_no_change(self.snapshot());
            }
            return SessionOutput::consumed_no_change(PanelSnapshot::default());
        }

        // Cancel only the uncommitted word. Never steal native word deletion
        // or undo while idle, nor Ctrl+Shift+Z (redo).
        if self.is_composing()
            && key.modifiers.ctrl()
            && !key.modifiers.shift()
            && !key.modifiers.alt()
            && !key.modifiers.win()
            && (key.vk == vk::BACK || key.vk == u16::from(b'Z'))
        {
            self.reset();
            return SessionOutput::clear();
        }

        // Leave other shortcuts to the host.
        if key.modifiers.ctrl() || key.modifiers.alt() || key.modifiers.win() {
            return SessionOutput::pass_through(self.snapshot());
        }

        match key.vk {
            vk::BACK => return self.handle_backspace(provider),
            vk::ESCAPE => {
                if self.is_composing() {
                    self.reset();
                    return SessionOutput::clear();
                }
                return SessionOutput::pass_through(self.snapshot());
            }
            vk::SPACE => {
                if self.is_composing() {
                    return self.commit_active(true);
                }
                return SessionOutput::pass_through(self.snapshot());
            }
            vk::RETURN => {
                if self.is_composing() {
                    return self.commit_active(false);
                }
                return SessionOutput::pass_through(self.snapshot());
            }
            vk::LEFT | vk::RIGHT | vk::UP | vk::DOWN | vk::PAGE_UP | vk::PAGE_DOWN => {
                if self.is_composing() && !self.candidates.is_empty() {
                    return self.handle_arrow(provider, key.vk);
                }
                return SessionOutput::pass_through(self.snapshot());
            }
            _ => {}
        }

        let Some(ch) = key.as_char() else {
            return SessionOutput::pass_through(self.snapshot());
        };

        if ch.is_ascii_alphabetic() {
            self.raw_buffer.push(ch);
            self.refresh_candidates(provider);
            return SessionOutput::update_composition(self.snapshot());
        }

        if let Some(digit) = ch.to_digit(10) {
            if self.is_composing() && (1..=9).contains(&digit) {
                if let Some(index) = self.grid.index_for_digit(digit) {
                    if let Some(candidate) = self.candidates.get(index) {
                        let word = candidate.word.clone();
                        self.reset();
                        return SessionOutput::commit(self.format_commit(word, true));
                    }
                }
                return SessionOutput::pass_through(self.snapshot());
            }
            return SessionOutput::pass_through(self.snapshot());
        }

        if self.is_composing() && ch.is_ascii_punctuation() {
            let mut text = self.active_word().to_owned();
            text.push(ch);
            self.reset();
            return SessionOutput::commit(text);
        }

        SessionOutput::pass_through(self.snapshot())
    }

    fn handle_backspace<P: CandidateProvider>(&mut self, provider: &P) -> SessionOutput {
        if !self.is_composing() {
            return SessionOutput::pass_through(self.snapshot());
        }
        self.raw_buffer.pop();
        if self.raw_buffer.is_empty() {
            self.reset();
            return SessionOutput::clear();
        }
        self.refresh_candidates(provider);
        SessionOutput::update_composition(self.snapshot())
    }

    fn handle_arrow<P: CandidateProvider>(&mut self, provider: &P, arrow_vk: u16) -> SessionOutput {
        match arrow_vk {
            vk::LEFT => self.grid.move_left(),
            vk::RIGHT => self.grid.move_right(),
            vk::UP => self.grid.move_up(),
            vk::DOWN => self.grid.move_down(),
            vk::PAGE_UP => self.grid.page(false),
            vk::PAGE_DOWN => self.grid.page(true),
            _ => return SessionOutput::pass_through(self.snapshot()),
        }
        self.refresh_annotation(provider);
        SessionOutput::update_composition(self.snapshot())
    }

    /// Prepare a click without changing keyboard selection or retiring the
    /// composition. The owning TSF thread confirms the edit separately.
    pub fn candidate_commit(&self, index: usize) -> Option<String> {
        self.candidates
            .get(index)
            .map(|c| self.format_commit(c.word.clone(), true))
    }

    fn commit_active(&mut self, with_trailing_space: bool) -> SessionOutput {
        let word = self.active_word().to_owned();
        self.reset();
        SessionOutput::commit(self.format_commit(word, with_trailing_space))
    }

    fn format_commit(&self, mut word: String, with_trailing_space: bool) -> String {
        if with_trailing_space && self.config.commit_word_with_space && !word.is_empty() {
            let starts_with_digit = word.chars().next().is_some_and(|c| c.is_ascii_digit());
            let ends_with_apostrophe = word.ends_with('\'');
            if !starts_with_digit && !ends_with_apostrophe {
                word.push(' ');
            }
        }
        word
    }

    fn refresh_candidates<P: CandidateProvider>(&mut self, provider: &P) {
        self.candidates = provider.candidates(&self.raw_buffer);
        self.grid.reset(self.candidates.len());
        self.refresh_annotation(provider);
    }

    fn refresh_annotation<P: CandidateProvider>(&mut self, provider: &P) {
        if !self.config.show_annotation {
            self.active_annotation = None;
            return;
        }
        let word = self.active_word();
        self.active_annotation = if word.is_empty() {
            None
        } else {
            provider.annotation(word)
        };
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use hallelujah_protocol::CandidateSource;

    struct FakeProvider;

    impl CandidateProvider for FakeProvider {
        fn candidates(&self, input: &str) -> Vec<CandidateItem> {
            match input.to_lowercase().as_str() {
                "a" => vec![
                    CandidateItem::new(input, CandidateSource::Exact, 0),
                    CandidateItem::new("and", CandidateSource::Prefix, 100),
                    CandidateItem::new("algorithm", CandidateSource::Prefix, 90),
                    CandidateItem::new("all", CandidateSource::Prefix, 80),
                    CandidateItem::new("are", CandidateSource::Prefix, 70),
                    CandidateItem::new("as", CandidateSource::Prefix, 60),
                    CandidateItem::new("at", CandidateSource::Prefix, 50),
                    CandidateItem::new("also", CandidateSource::Prefix, 40),
                    CandidateItem::new("about", CandidateSource::Prefix, 30),
                ],
                "alg" => vec![
                    CandidateItem::new("alg", CandidateSource::Exact, 0),
                    CandidateItem::new("algorithm", CandidateSource::Prefix, 100),
                    CandidateItem::new("algorithms", CandidateSource::Prefix, 90),
                ],
                "al" => vec![
                    CandidateItem::new("al", CandidateSource::Exact, 0),
                    CandidateItem::new("all", CandidateSource::Prefix, 100),
                ],
                _ => vec![CandidateItem::new(input, CandidateSource::Exact, 0)],
            }
        }

        fn annotation(&self, word: &str) -> Option<WordAnnotation> {
            (word.eq_ignore_ascii_case("algorithm")).then(|| WordAnnotation {
                ipa: "ˈælgərɪðəm".to_owned(),
                translations: vec!["n. 算法".to_owned()],
            })
        }
    }

    #[test]
    fn type_navigate_and_commit_with_space_or_enter() {
        let provider = FakeProvider;
        let mut session = InputSession::default();

        // Typing "alg" updates composition.
        for ch in ['a', 'l', 'g'] {
            let out = session.handle_key(&provider, KeyInput::letter(ch));
            assert_eq!(out.action, KeyAction::UpdateComposition);
            assert!(out.show_candidates);
        }
        assert_eq!(session.raw_buffer(), "alg");
        assert_eq!(session.active_word(), "alg");

        // Right arrow selects "algorithm" and populates annotation.
        let out = session.handle_key(&provider, KeyInput::key_down(vk::RIGHT, None));
        assert_eq!(out.action, KeyAction::UpdateComposition);
        assert_eq!(out.text, "algorithm");
        assert_eq!(out.snapshot.active_index, 1);
        assert_eq!(
            out.snapshot
                .active_annotation
                .as_ref()
                .map(|a| a.ipa.as_str()),
            Some("ˈælgərɪðəm")
        );

        // Space commits with trailing space.
        let committed = session.handle_key(&provider, KeyInput::key_down(vk::SPACE, Some(' ')));
        assert_eq!(committed.action, KeyAction::Commit);
        assert_eq!(committed.text, "algorithm ");
        assert!(!committed.show_candidates);
        assert!(!session.is_composing());

        // Enter commits without trailing space.
        for ch in ['a', 'l', 'g'] {
            session.handle_key(&provider, KeyInput::letter(ch));
        }
        session.handle_key(&provider, KeyInput::key_down(vk::RIGHT, None));
        let entered = session.handle_key(&provider, KeyInput::key_down(vk::RETURN, Some('\r')));
        assert_eq!(entered.action, KeyAction::Commit);
        assert_eq!(entered.text, "algorithm");
    }

    #[test]
    fn digit_selects_from_active_row_and_punctuation_appends() {
        let provider = FakeProvider;
        let mut session = InputSession::default();
        session.handle_key(&provider, KeyInput::letter('a'));
        // Expand then move to row 1 (col 0 = "also", col 1 = "about").
        session.handle_key(&provider, KeyInput::key_down(vk::DOWN, None));
        assert!(session.snapshot().grid_expanded);
        session.handle_key(&provider, KeyInput::key_down(vk::DOWN, None));
        let picked = session.handle_key(&provider, KeyInput::key_down(b'2' as u16, Some('2')));
        assert_eq!(picked.action, KeyAction::Commit);
        assert_eq!(picked.text, "about ");

        // Punctuation commits active word + punctuation without trailing space.
        for ch in ['a', 'l', 'g'] {
            session.handle_key(&provider, KeyInput::letter(ch));
        }
        session.handle_key(&provider, KeyInput::key_down(vk::RIGHT, None));
        let punct = session.handle_key(&provider, KeyInput::key_down(0xBC, Some(',')));
        assert_eq!(punct.action, KeyAction::Commit);
        assert_eq!(punct.text, "algorithm,");
    }

    #[test]
    fn backspace_escape_and_idle_passthrough() {
        let provider = FakeProvider;
        let mut session = InputSession::default();

        // Idle keys pass through.
        assert_eq!(
            session
                .handle_key(&provider, KeyInput::key_down(vk::SPACE, Some(' ')))
                .action,
            KeyAction::PassThrough
        );
        assert_eq!(
            session
                .handle_key(&provider, KeyInput::key_down(vk::ESCAPE, None))
                .action,
            KeyAction::PassThrough
        );
        assert_eq!(
            session
                .handle_key(&provider, KeyInput::key_down(b'1' as u16, Some('1')))
                .action,
            KeyAction::PassThrough
        );

        session.handle_key(&provider, KeyInput::letter('a'));
        session.handle_key(&provider, KeyInput::letter('l'));
        let back = session.handle_key(&provider, KeyInput::key_down(vk::BACK, None));
        assert_eq!(back.action, KeyAction::UpdateComposition);
        assert_eq!(back.text, "a");
        let cleared = session.handle_key(&provider, KeyInput::key_down(vk::BACK, None));
        assert_eq!(cleared.action, KeyAction::Clear);
        assert!(!session.is_composing());

        session.handle_key(&provider, KeyInput::letter('a'));
        let esc = session.handle_key(&provider, KeyInput::key_down(vk::ESCAPE, None));
        assert_eq!(esc.action, KeyAction::Clear);
        assert!(!session.is_composing());
    }

    #[test]
    fn cancel_word_does_not_replay_next_commit() {
        let mut session = InputSession::default();
        for vk in [vk::BACK, u16::from(b'Z')] {
            let cancel = KeyInput {
                modifiers: KeyModifiers::CTRL,
                ..KeyInput::key_down(vk, None)
            };
            for _ in 0..500 {
                assert_eq!(
                    session.handle_key(&FakeProvider, cancel).action,
                    KeyAction::PassThrough
                );
                let mut commits = String::new();
                for word in ["one", "a", "b", "c"] {
                    for ch in word.chars() {
                        session.handle_key(&FakeProvider, KeyInput::letter(ch));
                    }
                    if word == "a" {
                        assert_eq!(
                            session.handle_key(&FakeProvider, cancel).action,
                            KeyAction::Clear
                        );
                    } else {
                        let out =
                            session.handle_key(&FakeProvider, KeyInput::key_down(vk::SPACE, None));
                        assert_eq!(out.action, KeyAction::Commit);
                        commits.push_str(&out.text);
                    }
                    assert!(!session.is_composing());
                }
                assert_eq!(commits, "one b c ");
            }
        }
    }

    #[test]
    fn page_and_select_current_row_only_while_composing() {
        let mut session = InputSession::default();
        let page = KeyInput::key_down(vk::PAGE_DOWN, None);
        assert_eq!(
            session.handle_key(&FakeProvider, page).action,
            KeyAction::PassThrough
        );
        session.handle_key(&FakeProvider, KeyInput::letter('a'));
        assert_eq!(
            session
                .handle_key(&FakeProvider, page)
                .snapshot
                .active_index,
            7
        );
        let out = session.handle_key(&FakeProvider, KeyInput::key_down(50, Some('2')));
        assert_eq!(out.text, "about ");
    }

    #[test]
    fn ctrl_backtick_toggles_annotation_and_other_chords_pass_through() {
        let provider = FakeProvider;
        let mut session = InputSession::default();
        for ch in ['a', 'l', 'g'] {
            session.handle_key(&provider, KeyInput::letter(ch));
        }
        session.handle_key(&provider, KeyInput::key_down(vk::RIGHT, None));
        assert!(session.snapshot().active_annotation.is_some());

        let toggle = KeyInput {
            vk: vk::OEM_3,
            unicode_char: u32::from('`'),
            modifiers: KeyModifiers::CTRL,
            is_key_down: true,
        };
        let off = session.handle_key(&provider, toggle);
        assert_eq!(off.action, KeyAction::ConsumedNoChange);
        assert!(off.snapshot.active_annotation.is_none());

        let on = session.handle_key(&provider, toggle);
        assert_eq!(on.action, KeyAction::ConsumedNoChange);
        assert!(on.snapshot.active_annotation.is_some());

        let ctrl_c = KeyInput {
            vk: b'C' as u16,
            unicode_char: u32::from('c'),
            modifiers: KeyModifiers::CTRL,
            is_key_down: true,
        };
        assert_eq!(
            session.handle_key(&provider, ctrl_c).action,
            KeyAction::PassThrough
        );
    }
}
