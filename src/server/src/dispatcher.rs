//! Headless IPC request dispatcher coupling `Engine`, `InputSession`s, and a `UiSink`.
//!
//! Designed with zero Win32 UI dependency so it can be exercised directly in
//! unit and Named Pipe end-to-end tests.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Instant;

use hallelujah_engine::{
    vk, Engine, EngineResult, InputSession, KeyInput, SessionConfig, SubstitutionStore,
};
use hallelujah_protocol::{
    CaretRect, KeyAction, KeyModifiers, PanelSnapshot, PipeRequest, PipeResponse,
};

use crate::logger::DiagLogger;

/// Abstraction over candidate window UI updates.
///
/// Implemented by `hallelujah_ui::UiHandle` in production, [`NoopUiSink`] in
/// `--headless` mode, and mock sinks in automated tests.
pub trait UiSink: Send + Sync {
    fn update_panel(&self, snapshot: PanelSnapshot, caret: Option<CaretRect>);
    fn update_caret(&self, caret: CaretRect);
    fn hide_panel(&self);
}

/// No-op UI sink for `--headless` mode.
#[derive(Debug, Default, Clone, Copy)]
pub struct NoopUiSink;

impl UiSink for NoopUiSink {
    fn update_panel(&self, _snapshot: PanelSnapshot, _caret: Option<CaretRect>) {}
    fn update_caret(&self, _caret: CaretRect) {}
    fn hide_panel(&self) {}
}

impl<T: UiSink + ?Sized> UiSink for Arc<T> {
    fn update_panel(&self, snapshot: PanelSnapshot, caret: Option<CaretRect>) {
        (**self).update_panel(snapshot, caret);
    }

    fn update_caret(&self, caret: CaretRect) {
        (**self).update_caret(caret);
    }

    fn hide_panel(&self) {
        (**self).hide_panel();
    }
}

struct SessionEntry {
    session: InputSession,
    pid: u32,
    #[allow(dead_code)]
    process_name: String,
    last_caret: Option<CaretRect>,
}

impl SessionEntry {
    fn new(pid: u32, process_name: String, show_annotation: bool) -> Self {
        let config = SessionConfig {
            show_annotation,
            ..SessionConfig::default()
        };
        Self {
            session: InputSession::new(config),
            pid,
            process_name,
            last_caret: None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct SessionKey {
    connection: u64,
    id: u32,
}

struct ServerState {
    sessions: HashMap<SessionKey, SessionEntry>,
    panel_visible_session: Option<SessionKey>,
    revision: u64,
    pending_click: Option<(usize, Instant)>,
    show_annotations: bool,
}

impl ServerState {
    fn new(initial_show_annotations: bool) -> Self {
        Self {
            sessions: HashMap::new(),
            panel_visible_session: None,
            revision: 0,
            pending_click: None,
            show_annotations: initial_show_annotations,
        }
    }

    fn get_or_create_session(&mut self, session_id: SessionKey) -> &mut SessionEntry {
        let show_annotations = self.show_annotations;
        self.sessions
            .entry(session_id)
            .or_insert_with(|| SessionEntry::new(0, String::new(), show_annotations))
    }
}

enum UiCommand {
    None,
    UpdatePanel {
        snapshot: PanelSnapshot,
        caret: Option<CaretRect>,
    },
    UpdateCaret(CaretRect),
    HidePanel,
}

impl UiCommand {
    fn apply<U: UiSink>(self, ui: &U) {
        match self {
            Self::None => {}
            Self::UpdatePanel { snapshot, caret } => ui.update_panel(snapshot, caret),
            Self::UpdateCaret(caret) => ui.update_caret(caret),
            Self::HidePanel => ui.hide_panel(),
        }
    }
}

/// Optional callback invoked when `Ctrl+\`` inside a session changes the global
/// annotation toggle (so the tray menu checkmark can stay synchronized).
type AnnotationChangedCallback = Box<dyn Fn(bool) + Send + Sync>;

/// Dispatches decoded [`PipeRequest`] messages across per-session [`InputSession`]s.
pub struct ServerDispatcher<U: UiSink> {
    engine: Arc<Engine>,
    ui: U,
    substitutions_path: Option<PathBuf>,
    // Serialize mutations through UI enqueue, without holding state across a sink call.
    dispatch_order: Mutex<()>,
    state: Mutex<ServerState>,
    on_annotation_changed: Mutex<Option<AnnotationChangedCallback>>,
    logger: Option<Arc<DiagLogger>>,
}

struct RequestLogMeta {
    composing: Option<bool>,
    candidate_count: Option<usize>,
}

impl RequestLogMeta {
    const NONE: Self = Self {
        composing: None,
        candidate_count: None,
    };
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl<U: UiSink> ServerDispatcher<U> {
    /// Creates a new dispatcher backed by `engine` and `ui`.
    pub fn new(
        engine: Arc<Engine>,
        ui: U,
        substitutions_path: Option<PathBuf>,
        initial_show_annotations: bool,
    ) -> Self {
        Self {
            engine,
            ui,
            substitutions_path,
            dispatch_order: Mutex::new(()),
            state: Mutex::new(ServerState::new(initial_show_annotations)),
            on_annotation_changed: Mutex::new(None),
            logger: None,
        }
    }

    /// Attaches an optional opt-in diagnostic logger.
    pub fn with_logger(mut self, logger: Option<Arc<DiagLogger>>) -> Self {
        self.logger = logger;
        self
    }

    fn log(&self, tag: &str, message: impl FnOnce() -> String) {
        if let Some(logger) = &self.logger {
            logger.log(tag, &message());
        }
    }

    fn apply_ui_cmd(&self, mut cmd: UiCommand, session_id: Option<SessionKey>) {
        if let UiCommand::UpdatePanel { snapshot, .. } = &mut cmd {
            let mut state = lock(&self.state);
            state.revision = state.revision.wrapping_add(1).max(1);
            state.pending_click = None;
            snapshot.revision = state.revision;
        } else if matches!(cmd, UiCommand::HidePanel) {
            lock(&self.state).pending_click = None;
        }
        if let Some(logger) = &self.logger {
            match &cmd {
                UiCommand::None => {}
                UiCommand::UpdatePanel { snapshot, caret } => {
                    logger.log(
                        "ui",
                        &format!(
                            "UpdatePanel sid={session_id:?} bytes={} candidates={} active={} caret={caret:?}",
                            snapshot.preedit.len(),
                            snapshot.candidates.len(),
                            snapshot.active_index
                        ),
                    );
                }
                UiCommand::UpdateCaret(caret) => {
                    logger.log(
                        "ui",
                        &format!("UpdateCaret sid={session_id:?} caret={caret:?}"),
                    );
                }
                UiCommand::HidePanel => {
                    logger.log("ui", &format!("HidePanel sid={session_id:?}"));
                }
            }
        }
        cmd.apply(&self.ui);
    }

    /// Preview only the footer. Keep the keyboard selection and panel revision intact.
    pub fn hover_candidate(&self, revision: u64, index: Option<usize>) {
        let _order = lock(&self.dispatch_order);
        let (mut snapshot, caret) = {
            let state = lock(&self.state);
            if !state.show_annotations || revision != state.revision {
                return;
            }
            let Some(key) = state.panel_visible_session else {
                return;
            };
            let Some(entry) = state.sessions.get(&key) else {
                return;
            };
            (entry.session.snapshot(), entry.last_caret)
        };
        if let Some(index) = index {
            let Some(item) = snapshot.candidates.get(index) else {
                return;
            };
            snapshot.active_annotation = self.engine.annotation(&item.word);
        }
        snapshot.revision = revision;
        self.ui.update_panel(snapshot, caret);
    }

    /// Arm a one-shot pull on the owning pipe. The window notification itself
    /// contains no candidate, pointer, or text and grants no right to edit.
    pub fn queue_click(&self, revision: u64, index: usize) -> Option<(u32, u32)> {
        let _order = lock(&self.dispatch_order);
        let mut state = lock(&self.state);
        let owner = state.panel_visible_session?;
        if revision != state.revision {
            return None;
        }
        let entry = state.sessions.get(&owner)?;
        entry.session.candidate_commit(index)?;
        let pid = entry.pid;
        state.pending_click = Some((index, Instant::now()));
        Some((pid, owner.id))
    }

    fn take_click(&self, owner: SessionKey, revision: u64) -> PipeResponse {
        let _order = lock(&self.dispatch_order);
        let mut state = lock(&self.state);
        let commit = (|| {
            if state.panel_visible_session != Some(owner) || revision != state.revision {
                return None;
            }
            let (index, when) = state.pending_click.take()?;
            if when.elapsed() > std::time::Duration::from_secs(1) {
                return None;
            }
            state.sessions.get(&owner)?.session.candidate_commit(index)
        })();
        PipeResponse::KeyResponse {
            action: if commit.is_some() {
                KeyAction::Commit
            } else {
                KeyAction::PassThrough
            },
            text: commit.unwrap_or_default(),
            cursor_pos: 0,
            show_candidates: false,
        }
    }

    /// Registers a callback invoked when a keystroke toggles annotation visibility.
    pub fn set_annotation_changed_callback<F>(&self, callback: F)
    where
        F: Fn(bool) + Send + Sync + 'static,
    {
        *lock(&self.on_annotation_changed) = Some(Box::new(callback));
    }

    /// Returns a clone of the shared engine handle.
    pub fn engine(&self) -> Arc<Engine> {
        Arc::clone(&self.engine)
    }

    /// Returns a reference to the UI sink.
    pub fn ui(&self) -> &U {
        &self.ui
    }

    /// Returns whether `[IPA]` / Chinese annotations are currently enabled.
    pub fn show_annotations(&self) -> bool {
        lock(&self.state).show_annotations
    }

    /// Returns the number of tracked sessions.
    pub fn session_count(&self) -> usize {
        lock(&self.state).sessions.len()
    }

    /// Toggles annotation visibility globally across all existing and future sessions.
    pub fn toggle_annotations(&self) -> bool {
        let _order = lock(&self.dispatch_order);
        let toggle_key = KeyInput {
            vk: vk::OEM_3,
            unicode_char: u32::from('`'),
            modifiers: KeyModifiers::CTRL,
            is_key_down: true,
        };

        let (new_enabled, ui_cmd) = {
            let mut state = lock(&self.state);
            let new_enabled = !state.show_annotations;
            state.show_annotations = new_enabled;

            let mut ui_cmd = UiCommand::None;
            let active_visible = state.panel_visible_session;
            for (&sid, entry) in &mut state.sessions {
                if entry.session.show_annotation() != new_enabled {
                    let out = entry.session.handle_key(self.engine.as_ref(), toggle_key);
                    if active_visible == Some(sid)
                        && out.show_candidates
                        && !out.snapshot.candidates.is_empty()
                    {
                        ui_cmd = UiCommand::UpdatePanel {
                            snapshot: out.snapshot,
                            caret: entry.last_caret,
                        };
                    }
                }
            }
            (new_enabled, ui_cmd)
        };

        self.apply_ui_cmd(ui_cmd, None);
        new_enabled
    }

    /// Cleans up all sessions belonging to a disconnected client pipe and forces
    /// the candidate panel to hide if it belonged to any removed session (or if
    /// no sessions remain while the panel is marked visible).
    ///
    /// Returns the list of session IDs that were actually removed from state.
    pub fn handle_client_disconnect(&self, session_ids: &[u32]) -> Vec<u32> {
        self.disconnect_sessions(0, session_ids)
    }

    pub(crate) fn disconnect_sessions(&self, connection: u64, session_ids: &[u32]) -> Vec<u32> {
        let _order = lock(&self.dispatch_order);
        let (removed_ids, ui_cmd, hid_panel) = {
            let mut state = lock(&self.state);
            let mut removed_ids = Vec::new();
            let mut panel_matched = false;

            for &id in session_ids {
                let session_id = SessionKey { connection, id };
                if state.sessions.remove(&session_id).is_some() {
                    removed_ids.push(id);
                }
                if state.panel_visible_session == Some(session_id) {
                    panel_matched = true;
                }
            }

            let panel_orphaned = state.sessions.is_empty() && state.panel_visible_session.is_some();
            if panel_matched || panel_orphaned {
                state.panel_visible_session = None;
                (removed_ids, UiCommand::HidePanel, true)
            } else {
                (removed_ids, UiCommand::None, false)
            }
        };

        self.log("disconnect", || {
            format!("client#{connection} requested={session_ids:?} removed={removed_ids:?} hid_panel={hid_panel}")
        });
        self.apply_ui_cmd(ui_cmd, None);
        removed_ids
    }

    /// Reloads Text-Expander rules from `data/substitutions.sqlite3` into the engine cache.
    pub fn reload_substitutions(&self) -> EngineResult<usize> {
        let Some(path) = &self.substitutions_path else {
            return Ok(self.engine.substitutions().len());
        };

        // Read all rows from disk and drop the temporary connection before
        // syncing changes back through the Engine's public methods.
        let disk_entries = {
            let store = SubstitutionStore::open(path)?;
            store.all()
        };

        let desired: HashMap<String, String> = disk_entries.into_iter().collect();
        let current: Vec<(String, String)> = self.engine.substitutions();
        let current_map: HashMap<&str, &str> = current
            .iter()
            .map(|(k, v)| (k.as_str(), v.as_str()))
            .collect();

        let to_remove: HashSet<String> = current
            .iter()
            .filter(|(k, _)| !desired.contains_key(k))
            .map(|(k, _)| k.clone())
            .collect();

        for key in to_remove {
            self.engine.remove_substitution(&key)?;
        }

        for (key, value) in &desired {
            if current_map.get(key.as_str()) != Some(&value.as_str()) {
                self.engine.add_substitution(key, value)?;
            }
        }

        Ok(desired.len())
    }

    /// Dispatches a single [`PipeRequest`] and executes any resulting UI updates.
    pub fn handle_request(&self, request: PipeRequest) -> PipeResponse {
        self.handle_client_request(0, request)
    }

    pub(crate) fn handle_client_request(
        &self,
        connection: u64,
        request: PipeRequest,
    ) -> PipeResponse {
        let key = |id| SessionKey { connection, id };
        let log_ctx = self
            .logger
            .as_ref()
            .map(|_| (Instant::now(), format_request(&request)));

        let (response, meta) = match request {
            PipeRequest::Ping { seq } => (PipeResponse::Pong { seq }, RequestLogMeta::NONE),
            PipeRequest::SessionActivate {
                session_id,
                pid,
                process_name,
            } => self.handle_session_activate(key(session_id), pid, process_name),
            PipeRequest::SessionDeactivate { session_id } => {
                self.handle_session_deactivate(key(session_id))
            }
            PipeRequest::FocusLost { session_id } => self.handle_focus_lost(key(session_id)),
            PipeRequest::TakeClick {
                session_id,
                revision,
            } => (
                self.take_click(key(session_id), revision),
                RequestLogMeta::NONE,
            ),
            PipeRequest::CaretUpdate {
                session_id,
                left,
                top,
                right,
                bottom,
                dpi,
                hwnd: _,
            } => self.handle_caret_update(
                key(session_id),
                CaretRect::new(left, top, right, bottom, dpi),
            ),
            PipeRequest::KeyEvent {
                session_id,
                vk,
                scan_code: _,
                unicode_char,
                modifiers,
                is_key_down,
            } => self.handle_key_event(key(session_id), vk, unicode_char, modifiers, is_key_down),
        };

        if let (Some(logger), Some((started, req_desc))) = (&self.logger, log_ctx) {
            let elapsed_us = started.elapsed().as_micros();
            logger.log(
                "ipc",
                &format!(
                    "client#{connection} req={req_desc} resp={} elapsed_us={elapsed_us} composing={:?} candidates={:?}",
                    format_response(&response),
                    meta.composing,
                    meta.candidate_count
                ),
            );
        }

        response
    }

    fn handle_session_activate(
        &self,
        session_id: SessionKey,
        pid: u32,
        process_name: String,
    ) -> (PipeResponse, RequestLogMeta) {
        let _order = lock(&self.dispatch_order);
        let ui_cmd = {
            let mut state = lock(&self.state);
            let show_annotations = state.show_annotations;
            state.sessions.insert(
                session_id,
                SessionEntry::new(pid, process_name, show_annotations),
            );

            if state.panel_visible_session == Some(session_id) {
                state.panel_visible_session = None;
                UiCommand::HidePanel
            } else {
                UiCommand::None
            }
        };
        self.apply_ui_cmd(ui_cmd, Some(session_id));
        (
            PipeResponse::Ack,
            RequestLogMeta {
                composing: Some(false),
                candidate_count: Some(0),
            },
        )
    }

    fn handle_session_deactivate(&self, session_id: SessionKey) -> (PipeResponse, RequestLogMeta) {
        let _order = lock(&self.dispatch_order);
        let ui_cmd = {
            let mut state = lock(&self.state);
            state.sessions.remove(&session_id);
            if state.panel_visible_session == Some(session_id) {
                state.panel_visible_session = None;
                UiCommand::HidePanel
            } else {
                UiCommand::None
            }
        };
        self.apply_ui_cmd(ui_cmd, Some(session_id));
        (
            PipeResponse::Ack,
            RequestLogMeta {
                composing: Some(false),
                candidate_count: Some(0),
            },
        )
    }

    fn handle_focus_lost(&self, session_id: SessionKey) -> (PipeResponse, RequestLogMeta) {
        let _order = lock(&self.dispatch_order);
        let ui_cmd = {
            let mut state = lock(&self.state);
            if let Some(entry) = state.sessions.get_mut(&session_id) {
                entry.session.reset();
                entry.last_caret = None;
            }
            if state.panel_visible_session == Some(session_id) {
                state.panel_visible_session = None;
                UiCommand::HidePanel
            } else {
                UiCommand::None
            }
        };
        self.apply_ui_cmd(ui_cmd, Some(session_id));
        (
            PipeResponse::Ack,
            RequestLogMeta {
                composing: Some(false),
                candidate_count: Some(0),
            },
        )
    }

    fn handle_caret_update(
        &self,
        session_id: SessionKey,
        rect: CaretRect,
    ) -> (PipeResponse, RequestLogMeta) {
        let _order = lock(&self.dispatch_order);
        let (ui_cmd, is_composing) = {
            let mut state = lock(&self.state);
            let entry = state.get_or_create_session(session_id);
            entry.last_caret = Some(rect);
            let is_composing = entry.session.is_composing();
            let ui_cmd = if is_composing && state.panel_visible_session == Some(session_id) {
                UiCommand::UpdateCaret(rect)
            } else {
                UiCommand::None
            };
            (ui_cmd, is_composing)
        };
        self.apply_ui_cmd(ui_cmd, Some(session_id));
        (
            PipeResponse::Ack,
            RequestLogMeta {
                composing: Some(is_composing),
                candidate_count: None,
            },
        )
    }

    fn handle_key_event(
        &self,
        session_id: SessionKey,
        vk_code: u16,
        unicode_char: u32,
        modifiers: KeyModifiers,
        is_key_down: bool,
    ) -> (PipeResponse, RequestLogMeta) {
        let order = lock(&self.dispatch_order);
        if !is_key_down {
            let (ui_cmd, is_composing) = {
                let mut state = lock(&self.state);
                let is_composing = state
                    .sessions
                    .get(&session_id)
                    .is_some_and(|e| e.session.is_composing());
                let ui_cmd = if state.panel_visible_session == Some(session_id) && !is_composing {
                    state.panel_visible_session = None;
                    UiCommand::HidePanel
                } else {
                    UiCommand::None
                };
                (ui_cmd, is_composing)
            };
            self.apply_ui_cmd(ui_cmd, Some(session_id));
            return (
                PipeResponse::KeyResponse {
                    action: KeyAction::PassThrough,
                    text: String::new(),
                    cursor_pos: 0,
                    show_candidates: false,
                },
                RequestLogMeta {
                    composing: Some(is_composing),
                    candidate_count: Some(0),
                },
            );
        }

        let key_input = KeyInput {
            vk: vk_code,
            unicode_char,
            modifiers,
            is_key_down,
        };

        let (response, ui_cmd, annotation_changed, meta) = {
            let mut state = lock(&self.state);

            let prev_global = state.show_annotations;
            let (out, caret, after_session_flag, is_composing) = {
                let entry = state.get_or_create_session(session_id);
                let out = entry.session.handle_key(self.engine.as_ref(), key_input);
                (
                    out,
                    entry.last_caret,
                    entry.session.show_annotation(),
                    entry.session.is_composing(),
                )
            };

            let annotation_changed = if after_session_flag != prev_global {
                state.show_annotations = after_session_flag;
                // Keep other existing sessions in sync with the Ctrl+` toggle.
                let toggle_key = KeyInput {
                    vk: vk::OEM_3,
                    unicode_char: u32::from('`'),
                    modifiers: KeyModifiers::CTRL,
                    is_key_down: true,
                };
                for (&sid, entry) in &mut state.sessions {
                    if sid != session_id && entry.session.show_annotation() != after_session_flag {
                        entry.session.handle_key(self.engine.as_ref(), toggle_key);
                    }
                }
                Some(after_session_flag)
            } else {
                None
            };

            let candidate_count = out.snapshot.candidates.len();
            let ui_cmd = if out.show_candidates && !out.snapshot.candidates.is_empty() {
                state.panel_visible_session = Some(session_id);
                UiCommand::UpdatePanel {
                    snapshot: out.snapshot,
                    caret,
                }
            } else if state.panel_visible_session == Some(session_id) {
                state.panel_visible_session = None;
                UiCommand::HidePanel
            } else {
                UiCommand::None
            };

            let response = PipeResponse::KeyResponse {
                action: out.action,
                text: out.text,
                cursor_pos: out.cursor_pos,
                show_candidates: out.show_candidates,
            };

            let meta = RequestLogMeta {
                composing: Some(is_composing),
                candidate_count: Some(candidate_count),
            };
            (response, ui_cmd, annotation_changed, meta)
        };

        // Issue UI updates and callbacks outside the state mutex.
        self.apply_ui_cmd(ui_cmd, Some(session_id));
        drop(order);
        if let Some(enabled) = annotation_changed {
            if let Some(cb) = lock(&self.on_annotation_changed).as_ref() {
                cb(enabled);
            }
        }

        (response, meta)
    }
}

fn format_request(request: &PipeRequest) -> String {
    match request {
        PipeRequest::Ping { seq } => format!("Ping(seq={seq})"),
        PipeRequest::SessionActivate {
            session_id,
            pid,
            process_name,
        } => format!("SessionActivate(sid={session_id}, pid={pid}, proc={process_name:?})"),
        PipeRequest::SessionDeactivate { session_id } => {
            format!("SessionDeactivate(sid={session_id})")
        }
        PipeRequest::FocusLost { session_id } => format!("FocusLost(sid={session_id})"),
        PipeRequest::TakeClick { session_id, revision } => format!("TakeClick(sid={session_id}, rev={revision})"),
        PipeRequest::CaretUpdate {
            session_id,
            left,
            top,
            right,
            bottom,
            dpi,
            hwnd,
        } => format!(
            "CaretUpdate(sid={session_id}, rect=({left},{top},{right},{bottom}), dpi={dpi}, hwnd=0x{hwnd:X})"
        ),
        PipeRequest::KeyEvent {
            session_id,
            is_key_down,
            ..
        } => format!("KeyEvent(sid={session_id}, down={is_key_down})"),
    }
}

fn format_response(response: &PipeResponse) -> String {
    match response {
        PipeResponse::Pong { seq } => format!("Pong(seq={seq})"),
        PipeResponse::Ack => "Ack".to_owned(),
        PipeResponse::KeyResponse {
            action,
            text,
            cursor_pos,
            show_candidates,
        } => format!(
            "KeyResponse(action={action:?}, bytes={}, cursor={cursor_pos}, show={show_candidates})",
            text.len()
        ),
        PipeResponse::Error { code, .. } => {
            format!("Error(code={code})")
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use hallelujah_engine::{
        PhonexIndex, PrefixIndex, SpellChecker, SqliteDictionary, SymSpell,
        DEFAULT_MAX_EDIT_DISTANCE, DEFAULT_PREFIX_LENGTH,
    };
    use rusqlite::Connection;
    use std::sync::Mutex;

    #[derive(Default)]
    struct MockUi {
        events: Mutex<Vec<MockUiEvent>>,
    }

    #[derive(Debug, Clone, PartialEq, Eq)]
    enum MockUiEvent {
        Panel {
            preedit: String,
            words: Vec<String>,
            has_annotation: bool,
            caret: Option<CaretRect>,
        },
        Caret(CaretRect),
        Hide,
    }

    impl UiSink for MockUi {
        fn update_panel(&self, snapshot: PanelSnapshot, caret: Option<CaretRect>) {
            lock(&self.events).push(MockUiEvent::Panel {
                preedit: snapshot.preedit,
                words: snapshot.candidates.into_iter().map(|c| c.word).collect(),
                has_annotation: snapshot.active_annotation.is_some(),
                caret,
            });
        }

        fn update_caret(&self, caret: CaretRect) {
            lock(&self.events).push(MockUiEvent::Caret(caret));
        }

        fn hide_panel(&self) {
            lock(&self.events).push(MockUiEvent::Hide);
        }
    }

    fn fixture_engine() -> Arc<Engine> {
        let words = [
            ("algorithm", 16_455_284u64),
            ("algorithms", 10_105_789),
            ("connectivity", 10_113_914),
        ];
        let index = PrefixIndex::from_entries(words);
        let conn = Connection::open_in_memory().expect("in-memory sqlite");
        conn.execute_batch(
            "CREATE TABLE words (word TEXT PRIMARY KEY, frequency INT, translation TEXT, ipa TEXT);
             CREATE TABLE cedict_pinyin (pinyin TEXT PRIMARY KEY, words TEXT);
             INSERT INTO words VALUES ('algorithm', 16455284, 'n. 算法', 'ˈælgərɪðəm');
             INSERT INTO cedict_pinyin VALUES ('suanfa', '算法\nalgorithm');",
        )
        .expect("seed fixture");
        let symspell = SymSpell::build(words, DEFAULT_MAX_EDIT_DISTANCE, DEFAULT_PREFIX_LENGTH);
        let checker = SpellChecker::new(PhonexIndex::default(), symspell);
        let subs = SubstitutionStore::open_in_memory().expect("in-memory substitutions");
        Arc::new(Engine::from_parts(
            index,
            Some(SqliteDictionary::from_connection(conn)),
            subs,
            Some(checker),
        ))
    }

    fn key(session_id: u32, vk_code: u16, ch: char) -> PipeRequest {
        PipeRequest::KeyEvent {
            session_id,
            vk: vk_code,
            scan_code: 0,
            unicode_char: u32::from(ch),
            modifiers: KeyModifiers::NONE,
            is_key_down: true,
        }
    }

    #[test]
    fn stale_click_cannot_commit_after_expiry_or_focus_loss() {
        let dispatcher = ServerDispatcher::new(fixture_engine(), NoopUiSink, None, true);
        for _ in 0..500 {
            dispatcher.handle_request(key(1, 65, 'a'));
            let revision = lock(&dispatcher.state).revision;
            let take = PipeRequest::TakeClick {
                session_id: 1,
                revision,
            };
            assert!(dispatcher.queue_click(revision, 0).is_some());
            lock(&dispatcher.state).pending_click.as_mut().unwrap().1 -=
                std::time::Duration::from_secs(2);
            assert!(matches!(
                dispatcher.handle_request(take.clone()),
                PipeResponse::KeyResponse {
                    action: KeyAction::PassThrough,
                    ..
                }
            ));
            assert!(dispatcher.queue_click(revision, 0).is_some());
            dispatcher.handle_request(PipeRequest::FocusLost { session_id: 1 });
            assert!(matches!(
                dispatcher.handle_request(take),
                PipeResponse::KeyResponse {
                    action: KeyAction::PassThrough,
                    ..
                }
            ));
        }
    }

    #[test]
    fn diagnostics_omit_keystrokes_and_committed_text() {
        assert_eq!(
            format_request(&key(1, 65, 'a')),
            format_request(&key(1, 66, 'b'))
        );
        let response = PipeResponse::KeyResponse {
            action: KeyAction::Commit,
            text: "private test string".into(),
            cursor_pos: 0,
            show_candidates: false,
        };
        assert!(!format_response(&response).contains("private"));
    }

    #[test]
    fn dispatches_lifecycle_caret_and_key_flow() {
        let ui = Arc::new(MockUi::default());
        let dispatcher = ServerDispatcher::new(fixture_engine(), Arc::clone(&ui), None, true);

        assert_eq!(
            dispatcher.handle_request(PipeRequest::Ping { seq: 7 }),
            PipeResponse::Pong { seq: 7 }
        );
        assert_eq!(
            dispatcher.handle_request(PipeRequest::SessionActivate {
                session_id: 1,
                pid: 42,
                process_name: "notepad.exe".to_owned(),
            }),
            PipeResponse::Ack
        );

        // Key-up always passes through without disturbing UI.
        assert_eq!(
            dispatcher.handle_request(PipeRequest::KeyEvent {
                session_id: 1,
                vk: b'A' as u16,
                scan_code: 0,
                unicode_char: u32::from('a'),
                modifiers: KeyModifiers::NONE,
                is_key_down: false,
            }),
            PipeResponse::KeyResponse {
                action: KeyAction::PassThrough,
                text: String::new(),
                cursor_pos: 0,
                show_candidates: false,
            }
        );

        for ch in ['a', 'l', 'g'] {
            let resp = dispatcher.handle_request(key(1, ch.to_ascii_uppercase() as u16, ch));
            assert!(matches!(
                resp,
                PipeResponse::KeyResponse {
                    action: KeyAction::UpdateComposition,
                    show_candidates: true,
                    ..
                }
            ));
        }

        let caret = CaretRect::new(100, 200, 102, 224, 144);
        assert_eq!(
            dispatcher.handle_request(PipeRequest::CaretUpdate {
                session_id: 1,
                left: caret.left,
                top: caret.top,
                right: caret.right,
                bottom: caret.bottom,
                dpi: caret.dpi,
                hwnd: 0x1234,
            }),
            PipeResponse::Ack
        );

        // Toggle annotations off via global tray action.
        assert!(!dispatcher.toggle_annotations());
        assert!(!dispatcher.show_annotations());

        // Focus loss clears composition and hides panel.
        assert_eq!(
            dispatcher.handle_request(PipeRequest::FocusLost { session_id: 1 }),
            PipeResponse::Ack
        );

        let events = lock(&ui.events);
        assert!(events
            .iter()
            .any(|ev| matches!(ev, MockUiEvent::Caret(c) if *c == caret)));
        assert_eq!(events.last(), Some(&MockUiEvent::Hide));
    }

    #[test]
    fn reload_substitutions_syncs_disk_changes() {
        let dir =
            std::env::temp_dir().join(format!("hallelujah-reload-subs-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("create temp dir");
        let db_path = dir.join("substitutions.sqlite3");

        let index = PrefixIndex::from_entries([("hello", 100u64)]);
        let subs = SubstitutionStore::open(&db_path).expect("open subs");
        let engine = Arc::new(Engine::from_parts(index, None, subs, None));
        let dispatcher =
            ServerDispatcher::new(Arc::clone(&engine), NoopUiSink, Some(db_path.clone()), true);

        // External write to the same SQLite file.
        {
            let mut ext = SubstitutionStore::open(&db_path).expect("open external");
            ext.add("btw", "by the way").expect("insert btw");
            ext.add("yem", "you expand me").expect("insert yem");
        }
        assert_eq!(dispatcher.reload_substitutions().expect("reload 1"), 2);
        assert_eq!(engine.substitution("btw").as_deref(), Some("by the way"));
        assert_eq!(engine.substitution("yem").as_deref(), Some("you expand me"));

        // Remove one externally and reload again.
        {
            let mut ext = SubstitutionStore::open(&db_path).expect("open external 2");
            assert!(ext.remove("btw").expect("remove btw"));
        }
        assert_eq!(dispatcher.reload_substitutions().expect("reload 2"), 1);
        assert_eq!(engine.substitution("btw"), None);
        assert_eq!(engine.substitution("yem").as_deref(), Some("you expand me"));

        drop(dispatcher);
        drop(engine);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn handle_client_disconnect_clears_session_and_hides_panel() {
        let ui = Arc::new(MockUi::default());
        let dispatcher = ServerDispatcher::new(fixture_engine(), Arc::clone(&ui), None, true);

        dispatcher.handle_request(PipeRequest::SessionActivate {
            session_id: 10,
            pid: 100,
            process_name: "app_a.exe".to_owned(),
        });
        dispatcher.handle_request(PipeRequest::SessionActivate {
            session_id: 20,
            pid: 200,
            process_name: "app_b.exe".to_owned(),
        });
        dispatcher.handle_request(key(20, b'A' as u16, 'a'));
        assert_eq!(dispatcher.session_count(), 2);

        // Disconnecting an unrelated session keeps session 20's panel visible.
        let removed_other = dispatcher.handle_client_disconnect(&[10]);
        assert_eq!(removed_other, vec![10]);
        assert_eq!(dispatcher.session_count(), 1);
        assert!(
            !lock(&ui.events).contains(&MockUiEvent::Hide),
            "unrelated disconnect must not hide active session's panel"
        );

        // Disconnecting the active/visible session removes it and emits HidePanel.
        let removed_active = dispatcher.handle_client_disconnect(&[20]);
        assert_eq!(removed_active, vec![20]);
        assert_eq!(dispatcher.session_count(), 0);
        assert_eq!(lock(&ui.events).last(), Some(&MockUiEvent::Hide));

        // Even with an empty session list, orphaned panel_visible_session is cleared.
        {
            let mut state = lock(&dispatcher.state);
            state.panel_visible_session = Some(SessionKey {
                connection: 0,
                id: 99,
            });
        }
        let hides_before = lock(&ui.events)
            .iter()
            .filter(|e| **e == MockUiEvent::Hide)
            .count();
        let removed_empty = dispatcher.handle_client_disconnect(&[]);
        assert!(removed_empty.is_empty());
        let hides_after = lock(&ui.events)
            .iter()
            .filter(|e| **e == MockUiEvent::Hide)
            .count();
        assert_eq!(hides_after, hides_before + 1);
        assert_eq!(lock(&dispatcher.state).panel_visible_session, None);
    }

    #[test]
    fn pass_through_when_not_composing_hides_stale_panel() {
        let ui = Arc::new(MockUi::default());
        let dispatcher = ServerDispatcher::new(fixture_engine(), Arc::clone(&ui), None, true);

        dispatcher.handle_request(PipeRequest::SessionActivate {
            session_id: 5,
            pid: 55,
            process_name: "notepad.exe".to_owned(),
        });

        // Simulate stale UI state: session is not composing, yet panel_visible_session is set.
        lock(&dispatcher.state).panel_visible_session = Some(SessionKey {
            connection: 0,
            id: 5,
        });

        let resp = dispatcher.handle_request(PipeRequest::KeyEvent {
            session_id: 5,
            vk: vk::LEFT,
            scan_code: 0,
            unicode_char: 0,
            modifiers: KeyModifiers::NONE,
            is_key_down: true,
        });
        assert!(matches!(
            resp,
            PipeResponse::KeyResponse {
                action: KeyAction::PassThrough,
                show_candidates: false,
                ..
            }
        ));
        assert_eq!(lock(&ui.events).last(), Some(&MockUiEvent::Hide));
        assert_eq!(lock(&dispatcher.state).panel_visible_session, None);

        // Same guarantee for key-up events.
        lock(&dispatcher.state).panel_visible_session = Some(SessionKey {
            connection: 0,
            id: 5,
        });
        lock(&ui.events).clear();
        let resp_up = dispatcher.handle_request(PipeRequest::KeyEvent {
            session_id: 5,
            vk: b'A' as u16,
            scan_code: 0,
            unicode_char: u32::from('a'),
            modifiers: KeyModifiers::NONE,
            is_key_down: false,
        });
        assert!(matches!(
            resp_up,
            PipeResponse::KeyResponse {
                action: KeyAction::PassThrough,
                show_candidates: false,
                ..
            }
        ));
        assert_eq!(lock(&ui.events).last(), Some(&MockUiEvent::Hide));
        assert_eq!(lock(&dispatcher.state).panel_visible_session, None);
    }
}
