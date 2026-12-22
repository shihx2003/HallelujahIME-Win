//! Pure state machine, DIP geometry, hit-testing, and keyboard focus ring for Plan A Preferences.
//!
//! Zero Win32 / Direct2D dependencies so all behavior is unit-testable headless.

use crate::layout::RectF;
use crate::{Preferences, SaveOutcome};
use hallelujah_protocol::{
    CandidateItem, CandidateSource, PanelSnapshot, SessionConfig, WordAnnotation,
};

pub const WIN_W_DIP: f32 = 720.0;
pub const WIN_H_DIP: f32 = 520.0;
pub const SIDEBAR_W_DIP: f32 = 180.0;
pub const FOOTER_H_DIP: f32 = 58.0;
pub const BANNER_H_DIP: f32 = 38.0;
pub const CONTENT_PAD_X: f32 = 24.0;
pub const TABLE_HEADER_H: f32 = 32.0;
pub const TABLE_ROW_H: f32 = 34.0;
pub const INPUT_H: f32 = 32.0;

pub const MAX_SHORTCUT_LEN: usize = 64;
pub const MAX_EXPANSION_LEN: usize = 4096;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PrefsPage {
    #[default]
    Appearance,
    Typing,
    Substitutions,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FocusId {
    NavAppearance,
    NavTyping,
    NavSubstitutions,
    LayoutVertical,
    LayoutHorizontal,
    GridCol(usize),
    ToggleAnnotations,
    ToggleHighlight,
    ToggleSpace,
    TogglePinyin,
    RawPos(usize),
    SwitchShortcut,
    SwitchShortcutClear,
    FilterEdit,
    ShortcutEdit,
    ExpansionEdit,
    SubSubmit,
    SubCancelEdit,
    RowEdit(usize),
    RowDelete(usize),
    BannerRetry,
    Cancel,
    Save,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BannerKind {
    SaveError { message: String, retryable: bool },
    PendingRule { message: String },
}

impl BannerKind {
    pub fn message(&self) -> &str {
        match self {
            Self::SaveError { message, .. } | Self::PendingRule { message } => message,
        }
    }

    pub fn is_retryable(&self) -> bool {
        matches!(
            self,
            Self::SaveError {
                retryable: true,
                ..
            }
        )
    }

    pub fn is_warning(&self) -> bool {
        matches!(self, Self::PendingRule { .. })
    }
}

/// Complete DIP layout geometry for the current Preferences state.
#[derive(Debug, Clone, Default)]
pub struct PrefsLayout {
    pub width: f32,
    pub height: f32,
    pub sidebar_rect: RectF,
    pub nav_appearance: RectF,
    pub nav_typing: RectF,
    pub nav_substitutions: RectF,
    pub content_rect: RectF,
    pub title_rect: RectF,
    pub footer_rect: RectF,
    pub dirty_rect: RectF,
    pub cancel_btn: RectF,
    pub save_btn: RectF,
    pub banner_rect: Option<RectF>,
    pub banner_retry_btn: Option<RectF>,

    // Appearance page
    pub preview_card: Option<RectF>,
    pub layout_vertical_card: Option<RectF>,
    pub layout_horizontal_card: Option<RectF>,
    pub grid_card: Option<RectF>,
    pub grid_buttons: Vec<(usize, RectF)>,
    pub appearance_toggles_card: Option<RectF>,
    pub toggle_annotations_row: Option<RectF>,
    pub toggle_annotations_switch: Option<RectF>,
    pub toggle_highlight_row: Option<RectF>,
    pub toggle_highlight_switch: Option<RectF>,

    // Typing page
    pub typing_toggles_card: Option<RectF>,
    pub toggle_space_row: Option<RectF>,
    pub toggle_space_switch: Option<RectF>,
    pub toggle_pinyin_row: Option<RectF>,
    pub toggle_pinyin_switch: Option<RectF>,
    pub pinyin_pos_card: Option<RectF>,
    pub raw_pos_enabled: bool,
    pub raw_pos_buttons: Vec<(usize, RectF)>,
    pub pinyin_chips_well: Option<RectF>,
    pub switch_shortcut_card: Option<RectF>,
    pub switch_shortcut_pill: Option<RectF>,
    pub switch_shortcut_clear_btn: Option<RectF>,

    // Substitutions page
    pub filter_edit_rect: Option<RectF>,
    pub shortcut_edit_rect: Option<RectF>,
    pub expansion_edit_rect: Option<RectF>,
    pub sub_submit_btn: Option<RectF>,
    pub sub_cancel_edit_btn: Option<RectF>,
    pub validation_rect: Option<RectF>,
    pub table_card: Option<RectF>,
    pub table_header: Option<RectF>,
    pub table_body: Option<RectF>,
    pub scrollbar_track: Option<RectF>,
    pub scrollbar_thumb: Option<RectF>,
    pub visible_rows: Vec<TableRowLayout>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TableRowLayout {
    /// Index into `draft_substitutions`.
    pub data_index: usize,
    pub row_rect: RectF,
    pub shortcut_rect: RectF,
    pub expansion_rect: RectF,
    pub edit_btn: RectF,
    pub delete_btn: RectF,
}

pub fn dip_to_px(dip: f32, dpi: u32) -> i32 {
    let scale = dpi.max(72) as f32 / 96.0;
    (dip * scale).round() as i32
}

pub fn px_to_dip(px: i32, dpi: u32) -> f32 {
    let scale = dpi.max(72) as f32 / 96.0;
    px as f32 / scale
}

pub fn window_client_size_px(dpi: u32) -> (i32, i32) {
    (dip_to_px(WIN_W_DIP, dpi), dip_to_px(WIN_H_DIP, dpi))
}

#[derive(Debug, Clone)]
pub struct PrefsState {
    pub page: PrefsPage,
    pub saved_config: SessionConfig,
    pub draft_config: SessionConfig,
    pub original_substitutions: Vec<(String, String)>,
    pub draft_substitutions: Vec<(String, String)>,
    pub filter_text: String,
    pub shortcut_text: String,
    pub expansion_text: String,
    pub editing_key: Option<String>,
    pub selected_key: Option<String>,
    pub scroll_offset_dip: f32,
    pub validation_error: Option<String>,
    pub banner: Option<BannerKind>,
    pub saving: bool,
    pub recording_shortcut: bool,
    pub hovered: Option<FocusId>,
    pub focused: Option<FocusId>,
}

impl Default for PrefsState {
    fn default() -> Self {
        let cfg = SessionConfig {
            vertical: true,
            ..SessionConfig::default()
        };
        Self {
            page: PrefsPage::Appearance,
            saved_config: cfg,
            draft_config: cfg,
            original_substitutions: Vec::new(),
            draft_substitutions: Vec::new(),
            filter_text: String::new(),
            shortcut_text: String::new(),
            expansion_text: String::new(),
            editing_key: None,
            selected_key: None,
            scroll_offset_dip: 0.0,
            validation_error: None,
            banner: None,
            saving: false,
            recording_shortcut: false,
            hovered: None,
            focused: Some(FocusId::NavAppearance),
        }
    }
}

impl PrefsState {
    pub fn from_preferences(prefs: Preferences) -> Self {
        let mut state = Self {
            saved_config: prefs.config,
            draft_config: prefs.config,
            original_substitutions: prefs.substitutions.clone(),
            draft_substitutions: prefs.substitutions,
            ..Self::default()
        };
        state.draft_config.grid_columns = state.draft_config.grid_columns.clamp(5, 9);
        state.draft_config.raw_position = state.draft_config.raw_position.clamp(1, 9);
        state.saved_config.grid_columns = state.saved_config.grid_columns.clamp(5, 9);
        state.saved_config.raw_position = state.saved_config.raw_position.clamp(1, 9);
        state.sort_draft_substitutions();
        state
    }

    pub fn load_preferences(&mut self, prefs: Preferences) {
        let page = self.page;
        *self = Self::from_preferences(prefs);
        self.page = page;
        self.focused = Some(match page {
            PrefsPage::Appearance => FocusId::NavAppearance,
            PrefsPage::Typing => FocusId::NavTyping,
            PrefsPage::Substitutions => FocusId::NavSubstitutions,
        });
    }

    fn sort_draft_substitutions(&mut self) {
        self.draft_substitutions.sort_by(|a, b| a.0.cmp(&b.0));
    }

    pub fn is_dirty(&self) -> bool {
        self.draft_config != self.saved_config
            || self.draft_substitutions != self.original_substitutions
            || !self.shortcut_text.trim().is_empty()
            || !self.expansion_text.trim().is_empty()
    }

    pub fn set_page(&mut self, page: PrefsPage) {
        if self.page != page {
            self.page = page;
            self.hovered = None;
            self.validation_error = None;
            self.recording_shortcut = false;
        }
    }

    pub fn filtered_indices(&self) -> Vec<usize> {
        let q = self.filter_text.trim().to_ascii_lowercase();
        if q.is_empty() {
            return (0..self.draft_substitutions.len()).collect();
        }
        self.draft_substitutions
            .iter()
            .enumerate()
            .filter(|(_, (k, v))| {
                k.to_ascii_lowercase().contains(&q) || v.to_ascii_lowercase().contains(&q)
            })
            .map(|(i, _)| i)
            .collect()
    }

    pub fn clamp_scroll(&mut self, body_height_dip: f32) {
        let total = self.filtered_indices().len() as f32 * TABLE_ROW_H;
        let max_scroll = (total - body_height_dip).max(0.0);
        self.scroll_offset_dip = self.scroll_offset_dip.clamp(0.0, max_scroll);
    }

    pub fn scroll_by(&mut self, delta_dip: f32, body_height_dip: f32) {
        self.scroll_offset_dip += delta_dip;
        self.clamp_scroll(body_height_dip);
    }

    pub fn begin_edit_by_index(&mut self, data_index: usize) -> bool {
        let Some((k, v)) = self.draft_substitutions.get(data_index).cloned() else {
            return false;
        };
        self.editing_key = Some(k.clone());
        self.selected_key = Some(k.clone());
        self.shortcut_text = k;
        self.expansion_text = v;
        self.validation_error = None;
        self.banner = None;
        true
    }

    pub fn cancel_edit_row(&mut self) -> bool {
        if self.editing_key.take().is_some() {
            self.shortcut_text.clear();
            self.expansion_text.clear();
            self.validation_error = None;
            true
        } else {
            false
        }
    }

    pub fn delete_by_index(&mut self, data_index: usize) -> bool {
        if data_index >= self.draft_substitutions.len() {
            return false;
        }
        let (removed_key, _) = self.draft_substitutions.remove(data_index);
        if self.editing_key.as_deref() == Some(removed_key.as_str()) {
            self.editing_key = None;
            self.shortcut_text.clear();
            self.expansion_text.clear();
        }
        if self.selected_key.as_deref() == Some(removed_key.as_str()) {
            self.selected_key = None;
        }
        self.validation_error = None;
        self.banner = None;
        true
    }

    pub fn validate_and_submit_substitution(&mut self) -> bool {
        let raw_key = self.shortcut_text.trim();
        let key = raw_key.to_ascii_lowercase();
        let expansion = self
            .expansion_text
            .trim_end_matches(['\r', '\n'])
            .to_string();

        if key.is_empty() || !key.bytes().all(|b| b.is_ascii_alphabetic()) {
            self.validation_error = Some("ASCII letters A-Z only".to_string());
            return false;
        }
        if key.len() > MAX_SHORTCUT_LEN {
            self.validation_error = Some("Shortcut too long (max 64)".to_string());
            return false;
        }
        if expansion.trim().is_empty() {
            self.validation_error = Some("Expansion cannot be empty".to_string());
            return false;
        }
        if expansion.len() > MAX_EXPANSION_LEN {
            self.validation_error = Some("Expansion too long (max 4096 bytes)".to_string());
            return false;
        }

        if let Some(editing) = self.editing_key.clone() {
            if key != editing && self.draft_substitutions.iter().any(|(k, _)| k == &key) {
                self.validation_error = Some("Duplicate shortcut".to_string());
                return false;
            }
            if let Some(pos) = self
                .draft_substitutions
                .iter()
                .position(|(k, _)| k == &editing)
            {
                self.draft_substitutions.remove(pos);
            }
            self.draft_substitutions.push((key.clone(), expansion));
            self.sort_draft_substitutions();
            self.editing_key = None;
            self.selected_key = Some(key);
        } else {
            if self.draft_substitutions.iter().any(|(k, _)| k == &key) {
                self.validation_error = Some("Duplicate shortcut".to_string());
                return false;
            }
            self.draft_substitutions.push((key.clone(), expansion));
            self.sort_draft_substitutions();
            self.selected_key = Some(key);
        }

        self.shortcut_text.clear();
        self.expansion_text.clear();
        self.validation_error = None;
        if matches!(self.banner, Some(BannerKind::PendingRule { .. })) {
            self.banner = None;
        }
        true
    }

    pub fn prepare_save(&mut self) -> Option<(Preferences, Vec<(String, String)>)> {
        if self.saving {
            return None;
        }
        if !self.shortcut_text.trim().is_empty() || !self.expansion_text.trim().is_empty() {
            self.page = PrefsPage::Substitutions;
            self.banner = Some(BannerKind::PendingRule {
                message: "Add or clear pending substitution first.".to_string(),
            });
            return None;
        }
        self.banner = None;
        self.validation_error = None;
        self.saving = true;
        Some((
            Preferences {
                config: self.draft_config,
                substitutions: self.draft_substitutions.clone(),
            },
            self.original_substitutions.clone(),
        ))
    }

    /// Apply save outcome from backend. Returns `true` if the window should close/hide.
    pub fn apply_save_outcome(&mut self, outcome: SaveOutcome) -> bool {
        self.saving = false;
        match outcome {
            SaveOutcome::Saved { preferences } => {
                self.saved_config = preferences.config;
                self.draft_config = preferences.config;
                self.original_substitutions = preferences.substitutions.clone();
                self.draft_substitutions = preferences.substitutions;
                self.sort_draft_substitutions();
                self.editing_key = None;
                self.shortcut_text.clear();
                self.expansion_text.clear();
                self.validation_error = None;
                self.banner = None;
                true
            }
            SaveOutcome::SubstitutionsFailed { message } => {
                self.banner = Some(BannerKind::SaveError {
                    message,
                    retryable: true,
                });
                false
            }
            SaveOutcome::IniFailed {
                message,
                saved_substitutions,
            } => {
                // Keep draft intact and advance `original_substitutions` so Retry won't hit
                // a stale-substitution conflict after SQLite already committed.
                self.original_substitutions = saved_substitutions;
                self.banner = Some(BannerKind::SaveError {
                    message,
                    retryable: true,
                });
                false
            }
        }
    }

    /// Route an external error (e.g., tray error) into the inline banner without blocking.
    pub fn show_error_banner(&mut self, message: impl Into<String>) {
        self.banner = Some(BannerKind::SaveError {
            message: message.into(),
            retryable: false,
        });
    }

    /// External Ctrl+` toggle sync: never clobber the user's draft while Preferences has unsaved edits.
    pub fn apply_external_annotations(&mut self, enabled: bool) {
        if !self.is_dirty() {
            self.saved_config.show_annotation = enabled;
            self.draft_config.show_annotation = enabled;
        }
    }

    /// Handle Escape key. Returns `true` if the window should discard draft and hide.
    pub fn handle_escape(&mut self) -> bool {
        if self.recording_shortcut {
            self.recording_shortcut = false;
            return false;
        }
        if self.editing_key.is_some() {
            self.cancel_edit_row();
            return false;
        }
        !self.saving
    }

    pub fn focus_order(&self, layout: &PrefsLayout) -> Vec<FocusId> {
        let mut order = vec![
            FocusId::NavAppearance,
            FocusId::NavTyping,
            FocusId::NavSubstitutions,
        ];
        match self.page {
            PrefsPage::Appearance => {
                order.push(FocusId::LayoutVertical);
                order.push(FocusId::LayoutHorizontal);
                if !self.draft_config.vertical {
                    for col in 5..=9 {
                        order.push(FocusId::GridCol(col));
                    }
                }
                order.push(FocusId::ToggleAnnotations);
                order.push(FocusId::ToggleHighlight);
            }
            PrefsPage::Typing => {
                order.push(FocusId::ToggleSpace);
                order.push(FocusId::TogglePinyin);
                if self.draft_config.pinyin {
                    for pos in 1..=9 {
                        order.push(FocusId::RawPos(pos));
                    }
                }
                order.push(FocusId::SwitchShortcut);
                if self.draft_config.switch_shortcut
                    != hallelujah_protocol::SwitchShortcut::Disabled
                {
                    order.push(FocusId::SwitchShortcutClear);
                }
            }
            PrefsPage::Substitutions => {
                order.push(FocusId::FilterEdit);
                order.push(FocusId::ShortcutEdit);
                order.push(FocusId::ExpansionEdit);
                order.push(FocusId::SubSubmit);
                if self.editing_key.is_some() {
                    order.push(FocusId::SubCancelEdit);
                }
                for row in &layout.visible_rows {
                    order.push(FocusId::RowEdit(row.data_index));
                    order.push(FocusId::RowDelete(row.data_index));
                }
            }
        }
        if self.banner.as_ref().is_some_and(BannerKind::is_retryable) {
            order.push(FocusId::BannerRetry);
        }
        order.push(FocusId::Cancel);
        if !self.saving {
            order.push(FocusId::Save);
        }
        order
    }

    pub fn step_focus(&mut self, layout: &PrefsLayout, backwards: bool) -> FocusId {
        let order = self.focus_order(layout);
        if order.is_empty() {
            return FocusId::NavAppearance;
        }
        let next = match self
            .focused
            .and_then(|f| order.iter().position(|x| *x == f))
        {
            Some(idx) if backwards => (idx + order.len() - 1) % order.len(),
            Some(idx) => (idx + 1) % order.len(),
            None if backwards => order.len() - 1,
            None => 0,
        };
        let id = order[next];
        self.focused = Some(id);
        id
    }

    /// Realistic academic offline preview snapshot driven directly by draft settings.
    pub fn preview_snapshot(&self) -> PanelSnapshot {
        let entries: &[(&str, u64, &str, &[&str])] = &[
            ("alg", 18_500_000, "ælg", &["abbr. 算法；代数"]),
            (
                "algorithm",
                16_455_284,
                "ˈælgərɪðəm",
                &["n. 算法；计算程序"],
            ),
            ("algorithmic", 3_124_800, "ˌælgəˈrɪðmɪk", &["adj. 算法的"]),
            ("algebra", 6_837_784, "ˈældʒəbrə", &["n. 代数学"]),
            (
                "algebraic",
                2_262_216,
                "ˌældʒəˈbreɪɪk",
                &["adj. 代数的；代数学的"],
            ),
            (
                "algorithms",
                10_105_789,
                "ˈælgərɪðəmz",
                &["n. 算法（复数）"],
            ),
            ("algae", 2_068_644, "ˈældʒiː", &["n. 水藻；海藻"]),
            ("algerians", 612_300, "ælˈdʒɪəriənz", &["n. 阿尔及利亚人"]),
            ("algonquian", 386_400, "ælˈɡɒŋkwiən", &["n. 阿尔冈琴语族"]),
        ];

        let max_items = if self.draft_config.vertical {
            6
        } else {
            entries.len()
        };
        let candidates: Vec<CandidateItem> = entries
            .iter()
            .take(max_items)
            .enumerate()
            .map(|(i, (word, freq, _, _))| {
                let source = if i == 0 {
                    CandidateSource::Exact
                } else {
                    CandidateSource::Prefix
                };
                CandidateItem::new(*word, source, *freq)
            })
            .collect();

        let page_annotations: Vec<Option<WordAnnotation>> = entries
            .iter()
            .take(max_items)
            .map(|(_, _, ipa, gloss)| {
                Some(WordAnnotation {
                    ipa: (*ipa).to_string(),
                    translations: gloss.iter().map(|s| (*s).to_string()).collect(),
                })
            })
            .collect();

        let active_index = 1usize.min(candidates.len().saturating_sub(1));
        let active_annotation = page_annotations.get(active_index).cloned().flatten();

        PanelSnapshot {
            vertical: self.draft_config.vertical,
            typed_prefix: if self.draft_config.highlight_completion {
                "alg".to_string()
            } else {
                String::new()
            },
            page_annotations,
            revision: 0,
            preedit: "alg".to_string(),
            candidates,
            active_index,
            grid_columns: self.draft_config.grid_columns.clamp(5, 9),
            grid_expanded: false,
            visible_row_offset: 0,
            active_annotation,
        }
    }

    /// Compact live order chips for the Typing page (`raw_position` 1..=9).
    pub fn pinyin_preview_chips(&self) -> Vec<(usize, &'static str, bool)> {
        let mut items: Vec<(&'static str, bool)> =
            vec![("算法", false), ("algorithm", false), ("arithmetic", false)];
        let insert_idx = self
            .draft_config
            .raw_position
            .clamp(1, 9)
            .saturating_sub(1)
            .min(items.len());
        items.insert(insert_idx, ("suanfa", true));
        items
            .into_iter()
            .enumerate()
            .map(|(i, (label, is_raw))| (i + 1, label, is_raw))
            .collect()
    }
}

pub fn compute_layout(state: &mut PrefsState, width: f32, height: f32) -> PrefsLayout {
    let w = width.max(560.0);
    let h = height.max(420.0);
    let sidebar_w = SIDEBAR_W_DIP;
    let footer_h = FOOTER_H_DIP;
    let has_banner = state.banner.is_some();
    let banner_h = if has_banner { BANNER_H_DIP } else { 0.0 };
    let banner_gap = if has_banner { 8.0 } else { 0.0 };

    let sidebar_rect = RectF::new(0.0, 0.0, sidebar_w, h);
    let nav_appearance = RectF::new(12.0, 84.0, sidebar_w - 24.0, 38.0);
    let nav_typing = RectF::new(12.0, 126.0, sidebar_w - 24.0, 38.0);
    let nav_substitutions = RectF::new(12.0, 168.0, sidebar_w - 24.0, 38.0);

    let footer_y = h - footer_h;
    let footer_rect = RectF::new(sidebar_w, footer_y, w - sidebar_w, footer_h);
    let save_w = 84.0;
    let cancel_w = 80.0;
    let btn_h = 32.0;
    let btn_y = footer_y + (footer_h - btn_h) * 0.5;
    let save_btn = RectF::new(w - CONTENT_PAD_X - save_w, btn_y, save_w, btn_h);
    let cancel_btn = RectF::new(save_btn.x - 10.0 - cancel_w, btn_y, cancel_w, btn_h);
    let dirty_rect = RectF::new(sidebar_w + CONTENT_PAD_X, btn_y, 160.0, btn_h);

    let content_x = sidebar_w + CONTENT_PAD_X;
    let content_w = (w - sidebar_w - CONTENT_PAD_X * 2.0).max(200.0);
    let content_bottom = footer_y - banner_h - banner_gap;

    let (banner_rect, banner_retry_btn) = if let Some(ref banner) = state.banner {
        let br = RectF::new(content_x, footer_y - banner_h - 6.0, content_w, banner_h);
        let retry = if banner.is_retryable() {
            Some(RectF::new(br.right() - 72.0, br.y + 6.0, 62.0, 26.0))
        } else {
            None
        };
        (Some(br), retry)
    } else {
        (None, None)
    };

    let content_rect = RectF::new(sidebar_w, 0.0, w - sidebar_w, content_bottom);
    let title_rect = RectF::new(content_x, 16.0, content_w, 28.0);

    let mut layout = PrefsLayout {
        width: w,
        height: h,
        sidebar_rect,
        nav_appearance,
        nav_typing,
        nav_substitutions,
        content_rect,
        title_rect,
        footer_rect,
        dirty_rect,
        cancel_btn,
        save_btn,
        banner_rect,
        banner_retry_btn,
        ..Default::default()
    };

    match state.page {
        PrefsPage::Appearance => {
            let vertical = state.draft_config.vertical;
            let preview_y = 50.0;
            let preview_h = if vertical {
                if has_banner {
                    198.0
                } else {
                    218.0
                }
            } else {
                116.0
            };
            layout.preview_card = Some(RectF::new(content_x, preview_y, content_w, preview_h));

            let cards_y = preview_y + preview_h + 12.0;
            let card_gap = 12.0;
            let card_w = (content_w - card_gap) * 0.5;
            let card_h = if vertical && has_banner { 62.0 } else { 70.0 };
            layout.layout_vertical_card = Some(RectF::new(content_x, cards_y, card_w, card_h));
            layout.layout_horizontal_card = Some(RectF::new(
                content_x + card_w + card_gap,
                cards_y,
                card_w,
                card_h,
            ));

            let mut next_y = cards_y + card_h + 12.0;
            if !vertical {
                let grid_h = 52.0;
                let grid_card = RectF::new(content_x, next_y, content_w, grid_h);
                let seg_btn_w = 38.0;
                let seg_btn_h = 30.0;
                let seg_total_w = seg_btn_w * 5.0;
                let seg_x0 = grid_card.right() - 16.0 - seg_total_w;
                let seg_y = grid_card.y + (grid_h - seg_btn_h) * 0.5;
                for (idx, col) in (5..=9).enumerate() {
                    layout.grid_buttons.push((
                        col,
                        RectF::new(seg_x0 + idx as f32 * seg_btn_w, seg_y, seg_btn_w, seg_btn_h),
                    ));
                }
                layout.grid_card = Some(grid_card);
                next_y += grid_h + 12.0;
            }

            let row_h = if vertical && has_banner { 38.0 } else { 42.0 };
            let toggles_h = row_h * 2.0;
            let toggles_card = RectF::new(content_x, next_y, content_w, toggles_h);
            layout.appearance_toggles_card = Some(toggles_card);

            let sw_w = 40.0;
            let sw_h = 20.0;
            let r1 = RectF::new(content_x, next_y, content_w, row_h);
            let r2 = RectF::new(content_x, next_y + row_h, content_w, row_h);
            layout.toggle_annotations_row = Some(r1);
            layout.toggle_annotations_switch = Some(RectF::new(
                r1.right() - 16.0 - sw_w,
                r1.y + (row_h - sw_h) * 0.5,
                sw_w,
                sw_h,
            ));
            layout.toggle_highlight_row = Some(r2);
            layout.toggle_highlight_switch = Some(RectF::new(
                r2.right() - 16.0 - sw_w,
                r2.y + (row_h - sw_h) * 0.5,
                sw_w,
                sw_h,
            ));
        }
        PrefsPage::Typing => {
            let row_h = 46.0;
            let toggles_y = 54.0;
            let toggles_h = row_h * 2.0;
            layout.typing_toggles_card =
                Some(RectF::new(content_x, toggles_y, content_w, toggles_h));

            let sw_w = 40.0;
            let sw_h = 20.0;
            let r1 = RectF::new(content_x, toggles_y, content_w, row_h);
            let r2 = RectF::new(content_x, toggles_y + row_h, content_w, row_h);
            layout.toggle_space_row = Some(r1);
            layout.toggle_space_switch = Some(RectF::new(
                r1.right() - 16.0 - sw_w,
                r1.y + (row_h - sw_h) * 0.5,
                sw_w,
                sw_h,
            ));
            layout.toggle_pinyin_row = Some(r2);
            layout.toggle_pinyin_switch = Some(RectF::new(
                r2.right() - 16.0 - sw_w,
                r2.y + (row_h - sw_h) * 0.5,
                sw_w,
                sw_h,
            ));

            let pos_y = toggles_y + toggles_h + 14.0;
            let pos_h = 104.0;
            let pos_card = RectF::new(content_x, pos_y, content_w, pos_h);
            layout.pinyin_pos_card = Some(pos_card);
            layout.raw_pos_enabled = state.draft_config.pinyin;

            let seg_btn_w = 29.0;
            let seg_btn_h = 30.0;
            let seg_total_w = seg_btn_w * 9.0;
            let seg_x0 = pos_card.right() - 16.0 - seg_total_w;
            let seg_y = pos_card.y + 13.0;
            for pos in 1..=9 {
                layout.raw_pos_buttons.push((
                    pos,
                    RectF::new(
                        seg_x0 + (pos - 1) as f32 * seg_btn_w,
                        seg_y,
                        seg_btn_w,
                        seg_btn_h,
                    ),
                ));
            }
            layout.pinyin_chips_well = Some(RectF::new(
                pos_card.x + 16.0,
                pos_card.y + 56.0,
                pos_card.width - 32.0,
                34.0,
            ));

            let sw_card_y = pos_y + pos_h + 14.0;
            let sw_card_h = 54.0;
            let sw_card = RectF::new(content_x, sw_card_y, content_w, sw_card_h);
            let clear_w = 54.0;
            let pill_w = 158.0;
            let ctrl_h = 30.0;
            let ctrl_y = sw_card.y + (sw_card_h - ctrl_h) * 0.5;
            let clear_btn = RectF::new(sw_card.right() - 16.0 - clear_w, ctrl_y, clear_w, ctrl_h);
            let pill_rect = RectF::new(clear_btn.x - 8.0 - pill_w, ctrl_y, pill_w, ctrl_h);
            layout.switch_shortcut_card = Some(sw_card);
            layout.switch_shortcut_pill = Some(pill_rect);
            layout.switch_shortcut_clear_btn = Some(clear_btn);
        }
        PrefsPage::Substitutions => {
            let top_y = 54.0;
            let gap = 8.0;
            let filter_w = 104.0;
            let shortcut_w = 84.0;
            let editing = state.editing_key.is_some();
            let submit_w = 66.0;
            let cancel_edit_w = if editing { 56.0 } else { 0.0 };
            let cancel_gap = if editing { 6.0 } else { 0.0 };
            let expansion_w = (content_w
                - filter_w
                - shortcut_w
                - submit_w
                - cancel_edit_w
                - cancel_gap
                - gap * 3.0)
                .max(80.0);

            let filter_rect = RectF::new(content_x, top_y, filter_w, INPUT_H);
            let shortcut_rect = RectF::new(filter_rect.right() + gap, top_y, shortcut_w, INPUT_H);
            let expansion_rect =
                RectF::new(shortcut_rect.right() + gap, top_y, expansion_w, INPUT_H);
            let submit_rect = RectF::new(expansion_rect.right() + gap, top_y, submit_w, INPUT_H);

            layout.filter_edit_rect = Some(filter_rect);
            layout.shortcut_edit_rect = Some(shortcut_rect);
            layout.expansion_edit_rect = Some(expansion_rect);
            layout.sub_submit_btn = Some(submit_rect);
            if editing {
                layout.sub_cancel_edit_btn = Some(RectF::new(
                    submit_rect.right() + cancel_gap,
                    top_y,
                    cancel_edit_w,
                    INPUT_H,
                ));
            }

            let mut table_y = top_y + INPUT_H + 12.0;
            if state.validation_error.is_some() {
                layout.validation_rect = Some(RectF::new(
                    content_x,
                    top_y + INPUT_H + 4.0,
                    content_w,
                    18.0,
                ));
                table_y = top_y + INPUT_H + 26.0;
            }

            let avail_h = (content_bottom - 12.0 - table_y).max(120.0);
            let max_fit_rows = ((avail_h - TABLE_HEADER_H) / TABLE_ROW_H).floor().max(1.0);
            let table_h = TABLE_HEADER_H + max_fit_rows * TABLE_ROW_H;
            let table_card = RectF::new(content_x, table_y, content_w, table_h);
            let table_header = RectF::new(content_x, table_y, content_w, TABLE_HEADER_H);
            let table_body = RectF::new(
                content_x,
                table_y + TABLE_HEADER_H,
                content_w,
                (table_h - TABLE_HEADER_H).max(0.0),
            );
            layout.table_card = Some(table_card);
            layout.table_header = Some(table_header);
            layout.table_body = Some(table_body);

            state.clamp_scroll(table_body.height);
            let indices = state.filtered_indices();
            let total_h = indices.len() as f32 * TABLE_ROW_H;
            let has_scroll = total_h > table_body.height + 0.5;
            let sb_reserve = if has_scroll { 12.0 } else { 0.0 };

            if has_scroll {
                let track = RectF::new(
                    table_body.right() - 9.0,
                    table_body.y + 4.0,
                    5.0,
                    (table_body.height - 8.0).max(16.0),
                );
                let ratio = (table_body.height / total_h).clamp(0.12, 1.0);
                let thumb_h = (track.height * ratio).max(24.0);
                let max_scroll = (total_h - table_body.height).max(1.0);
                let thumb_y =
                    track.y + (track.height - thumb_h) * (state.scroll_offset_dip / max_scroll);
                layout.scrollbar_track = Some(track);
                layout.scrollbar_thumb = Some(RectF::new(track.x, thumb_y, track.width, thumb_h));
            }

            let shortcut_col_w = 100.0;
            let del_w = 48.0;
            let edit_w = 38.0;
            let action_gap = 6.0;
            let right_edge = table_body.right() - 10.0 - sb_reserve;

            for (vis_idx, data_index) in indices.into_iter().enumerate() {
                let y = table_body.y + vis_idx as f32 * TABLE_ROW_H - state.scroll_offset_dip;
                if y + TABLE_ROW_H <= table_body.y || y >= table_body.bottom() {
                    continue;
                }
                let row_rect =
                    RectF::new(table_body.x, y, table_body.width - sb_reserve, TABLE_ROW_H);
                let del_btn = RectF::new(right_edge - del_w, y + 6.0, del_w, 22.0);
                let edit_btn = RectF::new(del_btn.x - action_gap - edit_w, y + 6.0, edit_w, 22.0);
                let shortcut_rect = RectF::new(table_body.x + 14.0, y, shortcut_col_w, TABLE_ROW_H);
                let expansion_x = shortcut_rect.right() + 8.0;
                let expansion_w = (edit_btn.x - 10.0 - expansion_x).max(40.0);
                let expansion_rect = RectF::new(expansion_x, y, expansion_w, TABLE_ROW_H);
                layout.visible_rows.push(TableRowLayout {
                    data_index,
                    row_rect,
                    shortcut_rect,
                    expansion_rect,
                    edit_btn,
                    delete_btn: del_btn,
                });
            }
        }
    }

    layout
}

impl PrefsLayout {
    pub fn hit_test(&self, x: f32, y: f32) -> Option<FocusId> {
        if self.nav_appearance.contains(x, y) {
            return Some(FocusId::NavAppearance);
        }
        if self.nav_typing.contains(x, y) {
            return Some(FocusId::NavTyping);
        }
        if self.nav_substitutions.contains(x, y) {
            return Some(FocusId::NavSubstitutions);
        }
        if let Some(retry) = self.banner_retry_btn {
            if retry.contains(x, y) {
                return Some(FocusId::BannerRetry);
            }
        }
        if self.cancel_btn.contains(x, y) {
            return Some(FocusId::Cancel);
        }
        if self.save_btn.contains(x, y) {
            return Some(FocusId::Save);
        }

        // Appearance
        if self.layout_vertical_card.is_some_and(|r| r.contains(x, y)) {
            return Some(FocusId::LayoutVertical);
        }
        if self
            .layout_horizontal_card
            .is_some_and(|r| r.contains(x, y))
        {
            return Some(FocusId::LayoutHorizontal);
        }
        for &(col, r) in &self.grid_buttons {
            if r.contains(x, y) {
                return Some(FocusId::GridCol(col));
            }
        }
        if self
            .toggle_annotations_row
            .is_some_and(|r| r.contains(x, y))
        {
            return Some(FocusId::ToggleAnnotations);
        }
        if self.toggle_highlight_row.is_some_and(|r| r.contains(x, y)) {
            return Some(FocusId::ToggleHighlight);
        }

        // Typing
        if self.toggle_space_row.is_some_and(|r| r.contains(x, y)) {
            return Some(FocusId::ToggleSpace);
        }
        if self.toggle_pinyin_row.is_some_and(|r| r.contains(x, y)) {
            return Some(FocusId::TogglePinyin);
        }
        if self.raw_pos_enabled {
            for &(pos, r) in &self.raw_pos_buttons {
                if r.contains(x, y) {
                    return Some(FocusId::RawPos(pos));
                }
            }
        }
        if self.switch_shortcut_pill.is_some_and(|r| r.contains(x, y)) {
            return Some(FocusId::SwitchShortcut);
        }
        if self
            .switch_shortcut_clear_btn
            .is_some_and(|r| r.contains(x, y))
        {
            return Some(FocusId::SwitchShortcutClear);
        }

        // Substitutions
        if self.filter_edit_rect.is_some_and(|r| r.contains(x, y)) {
            return Some(FocusId::FilterEdit);
        }
        if self.shortcut_edit_rect.is_some_and(|r| r.contains(x, y)) {
            return Some(FocusId::ShortcutEdit);
        }
        if self.expansion_edit_rect.is_some_and(|r| r.contains(x, y)) {
            return Some(FocusId::ExpansionEdit);
        }
        if self.sub_submit_btn.is_some_and(|r| r.contains(x, y)) {
            return Some(FocusId::SubSubmit);
        }
        if self.sub_cancel_edit_btn.is_some_and(|r| r.contains(x, y)) {
            return Some(FocusId::SubCancelEdit);
        }
        if self.table_body.is_some_and(|r| r.contains(x, y)) {
            for row in &self.visible_rows {
                if row.edit_btn.contains(x, y) {
                    return Some(FocusId::RowEdit(row.data_index));
                }
                if row.delete_btn.contains(x, y) {
                    return Some(FocusId::RowDelete(row.data_index));
                }
            }
        }

        None
    }

    pub fn hit_test_table_row(&self, x: f32, y: f32) -> Option<usize> {
        let body = self.table_body?;
        if !body.contains(x, y) {
            return None;
        }
        self.visible_rows
            .iter()
            .find(|r| r.row_rect.contains(x, y))
            .map(|r| r.data_index)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_prefs() -> Preferences {
        Preferences {
            config: SessionConfig {
                vertical: true,
                highlight_completion: true,
                commit_word_with_space: true,
                show_annotation: true,
                pinyin: true,
                raw_position: 1,
                grid_columns: 7,
                switch_shortcut: hallelujah_protocol::SwitchShortcut::default(),
            },
            substitutions: vec![
                ("brb".to_string(), "be right back".to_string()),
                ("btw".to_string(), "by the way".to_string()),
            ],
        }
    }

    #[test]
    fn dirty_tracking_and_layout_transitions() {
        let mut s = PrefsState::from_preferences(sample_prefs());
        assert!(!s.is_dirty());

        let v_layout = compute_layout(&mut s, WIN_W_DIP, WIN_H_DIP);
        assert!(v_layout.grid_card.is_none());
        assert!(v_layout.grid_buttons.is_empty());

        s.draft_config.vertical = false;
        assert!(s.is_dirty());
        let h_layout = compute_layout(&mut s, WIN_W_DIP, WIN_H_DIP);
        assert!(h_layout.grid_card.is_some());
        assert_eq!(h_layout.grid_buttons.len(), 5);

        s.draft_config.grid_columns = 9;
        let snap = s.preview_snapshot();
        assert!(!snap.vertical);
        assert_eq!(snap.grid_columns, 9);
        assert_eq!(snap.typed_prefix, "alg");

        s.draft_config.highlight_completion = false;
        assert!(s.preview_snapshot().typed_prefix.is_empty());

        // Revert restores clean state.
        s.draft_config = s.saved_config;
        assert!(!s.is_dirty());
    }

    #[test]
    fn pinyin_chips_reflect_raw_position() {
        let mut s = PrefsState::from_preferences(sample_prefs());
        s.draft_config.raw_position = 1;
        assert_eq!(s.pinyin_preview_chips()[0], (1, "suanfa", true));
        s.draft_config.raw_position = 3;
        assert_eq!(s.pinyin_preview_chips()[2], (3, "suanfa", true));
        s.draft_config.raw_position = 9;
        assert_eq!(s.pinyin_preview_chips()[3], (4, "suanfa", true));
    }

    #[test]
    fn substitutions_crud_validation_and_filter() {
        let mut s = PrefsState::from_preferences(sample_prefs());
        s.page = PrefsPage::Substitutions;

        // Invalid key
        s.shortcut_text = "a1".to_string();
        s.expansion_text = "bad".to_string();
        assert!(!s.validate_and_submit_substitution());
        assert_eq!(
            s.validation_error.as_deref(),
            Some("ASCII letters A-Z only")
        );

        // Empty expansion
        s.shortcut_text = "ok".to_string();
        s.expansion_text = "   ".to_string();
        assert!(!s.validate_and_submit_substitution());
        assert_eq!(
            s.validation_error.as_deref(),
            Some("Expansion cannot be empty")
        );

        // Duplicate key
        s.shortcut_text = "BRB".to_string();
        s.expansion_text = "dup".to_string();
        assert!(!s.validate_and_submit_substitution());
        assert_eq!(s.validation_error.as_deref(), Some("Duplicate shortcut"));

        // Add valid key (lowercased and sorted)
        s.shortcut_text = "ASAP".to_string();
        s.expansion_text = "as soon as possible".to_string();
        assert!(s.validate_and_submit_substitution());
        assert!(s.validation_error.is_none());
        assert_eq!(s.draft_substitutions.len(), 3);
        assert_eq!(s.draft_substitutions[0].0, "asap");
        assert!(s.is_dirty());

        // Edit row -> rename to existing key fails
        assert!(s.begin_edit_by_index(0));
        s.shortcut_text = "btw".to_string();
        assert!(!s.validate_and_submit_substitution());
        assert_eq!(s.validation_error.as_deref(), Some("Duplicate shortcut"));

        // Edit row -> update value succeeds
        s.shortcut_text = "asap".to_string();
        s.expansion_text = "as soon as practicable".to_string();
        assert!(s.validate_and_submit_substitution());
        assert_eq!(s.draft_substitutions[0].1, "as soon as practicable");
        assert!(s.editing_key.is_none());

        // Escape cancels row edit first before closing
        assert!(s.begin_edit_by_index(1));
        assert!(!s.handle_escape());
        assert!(s.editing_key.is_none());
        assert!(s.handle_escape());

        // Filter
        s.filter_text = "way".to_string();
        assert_eq!(s.filtered_indices(), vec![2]);
        s.filter_text.clear();

        // Delete
        assert!(s.delete_by_index(0));
        assert_eq!(s.draft_substitutions.len(), 2);
    }

    #[test]
    fn pending_rule_blocks_save_and_switches_page() {
        let mut s = PrefsState::from_preferences(sample_prefs());
        s.page = PrefsPage::Appearance;
        s.shortcut_text = "imho".to_string();
        assert!(s.is_dirty());
        assert!(s.prepare_save().is_none());
        assert_eq!(s.page, PrefsPage::Substitutions);
        assert!(matches!(s.banner, Some(BannerKind::PendingRule { .. })));
        assert!(!s.saving);
    }

    #[test]
    fn save_outcomes_preserve_draft_and_advance_original_on_ini_failure() {
        let mut s = PrefsState::from_preferences(sample_prefs());
        s.draft_config.vertical = false;
        s.draft_substitutions
            .push(("ty".to_string(), "thank you".to_string()));
        s.sort_draft_substitutions();

        let (req, orig) = s.prepare_save().expect("save should start");
        assert!(s.saving);
        assert_eq!(orig.len(), 2);
        assert_eq!(req.substitutions.len(), 3);
        // Double-save while in flight is ignored.
        assert!(s.prepare_save().is_none());

        // Substitutions failure preserves draft and original.
        let close = s.apply_save_outcome(SaveOutcome::SubstitutionsFailed {
            message: "SQLite busy".to_string(),
        });
        assert!(!close);
        assert!(!s.saving);
        assert_eq!(s.original_substitutions.len(), 2);
        assert_eq!(s.draft_substitutions.len(), 3);
        assert!(!s.draft_config.vertical);
        assert!(s.banner.as_ref().is_some_and(BannerKind::is_retryable));

        // INI failure advances original_substitutions to committed SQLite list so Retry won't conflict.
        let committed = s.draft_substitutions.clone();
        let _ = s.prepare_save().expect("retry allowed");
        let close = s.apply_save_outcome(SaveOutcome::IniFailed {
            message: "ini read-only".to_string(),
            saved_substitutions: committed.clone(),
        });
        assert!(!close);
        assert!(!s.saving);
        assert_eq!(s.original_substitutions, committed);
        assert!(!s.draft_config.vertical);
        assert!(s.is_dirty());

        // Final retry succeeds and closes window cleanly.
        let (retry_req, retry_orig) = s.prepare_save().expect("second retry allowed");
        assert_eq!(retry_orig, committed);
        assert_eq!(retry_req.substitutions, committed);
        let close = s.apply_save_outcome(SaveOutcome::Saved {
            preferences: retry_req,
        });
        assert!(close);
        assert!(!s.saving);
        assert!(!s.is_dirty());
        assert!(s.banner.is_none());
    }

    #[test]
    fn external_annotation_toggle_does_not_clobber_dirty_draft() {
        let mut s = PrefsState::from_preferences(sample_prefs());
        s.apply_external_annotations(false);
        assert!(!s.draft_config.show_annotation);
        assert!(!s.saved_config.show_annotation);

        // User modifies draft; external toggle must not overwrite it.
        s.draft_config.vertical = false;
        assert!(s.is_dirty());
        s.apply_external_annotations(true);
        assert!(!s.draft_config.show_annotation);
        assert!(!s.saved_config.show_annotation);
    }

    #[test]
    fn dip_geometry_scales_cleanly_at_100_150_200() {
        assert_eq!(window_client_size_px(96), (720, 520));
        assert_eq!(window_client_size_px(144), (1080, 780));
        assert_eq!(window_client_size_px(192), (1440, 1040));

        let mut s = PrefsState::from_preferences(sample_prefs());
        for page in [
            PrefsPage::Appearance,
            PrefsPage::Typing,
            PrefsPage::Substitutions,
        ] {
            s.page = page;
            for banner in [false, true] {
                s.banner = if banner {
                    Some(BannerKind::SaveError {
                        message: "Write failed".to_string(),
                        retryable: true,
                    })
                } else {
                    None
                };
                let l = compute_layout(&mut s, WIN_W_DIP, WIN_H_DIP);
                assert!(l.cancel_btn.right() < l.save_btn.x);
                assert!(l.save_btn.right() <= WIN_W_DIP);
                if let Some(br) = l.banner_rect {
                    assert!(br.bottom() <= l.footer_rect.y);
                    assert!(br.y >= l.content_rect.bottom() - 2.0);
                }
                if let Some(tc) = l.table_card {
                    assert!(tc.bottom() <= l.content_rect.bottom());
                }
                if let Some(ac) = l.appearance_toggles_card {
                    assert!(ac.bottom() <= l.content_rect.bottom());
                }
            }
        }
    }

    #[test]
    fn focus_ring_cycles_per_page() {
        let mut s = PrefsState::from_preferences(sample_prefs());
        s.draft_config.vertical = false;
        let l = compute_layout(&mut s, WIN_W_DIP, WIN_H_DIP);
        let order = s.focus_order(&l);
        assert!(order.contains(&FocusId::GridCol(5)));
        assert!(order.contains(&FocusId::GridCol(9)));
        assert!(order.contains(&FocusId::Save));

        s.page = PrefsPage::Typing;
        s.draft_config.pinyin = false;
        let l2 = compute_layout(&mut s, WIN_W_DIP, WIN_H_DIP);
        let order2 = s.focus_order(&l2);
        assert!(!order2.contains(&FocusId::RawPos(1)));

        s.draft_config.pinyin = true;
        let order3 = s.focus_order(&l2);
        assert!(order3.contains(&FocusId::RawPos(1)));
        assert!(order3.contains(&FocusId::RawPos(9)));
    }

    #[test]
    fn disabled_raw_pos_is_not_hit_testable() {
        let mut s = PrefsState::from_preferences(sample_prefs());
        s.page = PrefsPage::Typing;
        s.draft_config.pinyin = false;
        let disabled_layout = compute_layout(&mut s, WIN_W_DIP, WIN_H_DIP);
        assert!(!disabled_layout.raw_pos_enabled);
        let btn1 = disabled_layout.raw_pos_buttons[0].1;
        assert_eq!(
            disabled_layout.hit_test(btn1.x + btn1.width * 0.5, btn1.y + btn1.height * 0.5),
            None
        );

        s.draft_config.pinyin = true;
        let enabled_layout = compute_layout(&mut s, WIN_W_DIP, WIN_H_DIP);
        assert!(enabled_layout.raw_pos_enabled);
        assert_eq!(
            enabled_layout.hit_test(btn1.x + btn1.width * 0.5, btn1.y + btn1.height * 0.5),
            Some(FocusId::RawPos(1))
        );
    }

    #[test]
    fn input_frame_padding_hit_tests_to_edit_focus() {
        let mut s = PrefsState::from_preferences(sample_prefs());
        s.page = PrefsPage::Substitutions;
        let l = compute_layout(&mut s, WIN_W_DIP, WIN_H_DIP);
        for (rect, expected) in [
            (l.filter_edit_rect.unwrap(), FocusId::FilterEdit),
            (l.shortcut_edit_rect.unwrap(), FocusId::ShortcutEdit),
            (l.expansion_edit_rect.unwrap(), FocusId::ExpansionEdit),
        ] {
            // Top-left padding region outside the centered 19 DIP child EDIT.
            assert_eq!(l.hit_test(rect.x + 2.0, rect.y + 2.0), Some(expected));
            // Bottom padding region.
            assert_eq!(
                l.hit_test(rect.x + rect.width * 0.5, rect.bottom() - 2.0),
                Some(expected)
            );
        }
    }
}
