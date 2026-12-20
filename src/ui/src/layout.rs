//! Pure geometry, layout, multi-monitor clamping, and hit-testing for the candidate panel.
//!
//! Zero Win32 / HWND / Direct2D dependencies so all layout behavior is unit-testable headless.

use hallelujah_protocol::{CaretRect, PanelSnapshot, WordAnnotation, LIST_PAGE_SIZE};

/// Minimum number of columns allowed in the grid (matches upstream `CandidatePanelState.m`).
pub const GRID_MIN_COLUMNS: usize = 5;
/// Maximum number of columns allowed in the grid (digits `1..=9` select within the active row).
pub const GRID_MAX_COLUMNS: usize = 9;
/// Default number of columns in the grid.
pub const GRID_DEFAULT_COLUMNS: usize = 7;
/// Maximum number of visible rows when the grid is expanded.
pub const GRID_MAX_VISIBLE_ROWS: usize = 5;

/// Outer padding around the candidate grid in DIPs.
pub const PANEL_PADDING: f32 = 4.0;
/// Height of a single candidate row in DIPs.
pub const ROW_HEIGHT: f32 = 28.0;
/// Horizontal inner padding inside a candidate highlight pill in DIPs.
pub const CELL_PADDING_X: f32 = 6.0;
/// Horizontal gap reserved between adjacent cells in DIPs.
pub const CELL_GAP_X: f32 = 4.0;
/// Vertical inset between row edges and the highlight pill in DIPs.
pub const SELECTION_GAP_Y: f32 = 2.0;
/// Minimum panel width in DIPs.
pub const MIN_PANEL_WIDTH: f32 = 64.0;
/// Minimum column width floor in DIPs when constrained by a narrow monitor.
pub const MIN_CELL_WIDTH: f32 = 44.0;
/// Maximum width cap for a single candidate column in DIPs.
pub const MAX_CELL_WIDTH: f32 = 160.0;
/// Spacing between the last candidate row and the footer divider in DIPs.
pub const FOOTER_TOP_GAP: f32 = 2.0;
/// Height of the subtle hairline divider above the annotation footer in DIPs.
pub const FOOTER_DIVIDER_HEIGHT: f32 = 1.0;
/// Top padding inside the annotation footer below the divider in DIPs.
pub const FOOTER_PADDING_TOP: f32 = 5.0;
/// Bottom padding inside the annotation footer in DIPs.
pub const FOOTER_PADDING_BOTTOM: f32 = 6.0;
/// Horizontal padding inside the annotation footer in DIPs.
pub const FOOTER_PADDING_X: f32 = 10.0;
/// Maximum footer width in DIPs before wrapping long translations.
pub const MAX_FOOTER_WIDTH: f32 = 420.0;
/// Vertical gap between caret rect and popup window in DIPs (at 96 DPI).
pub const CARET_GAP_DIP: f32 = 6.0;

/// Floating-point rectangle in DIPs relative to the popup client origin.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct RectF {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

impl RectF {
    pub const fn new(x: f32, y: f32, width: f32, height: f32) -> Self {
        Self {
            x,
            y,
            width,
            height,
        }
    }

    pub const fn right(&self) -> f32 {
        self.x + self.width
    }

    pub const fn bottom(&self) -> f32 {
        self.y + self.height
    }

    pub fn contains(&self, px: f32, py: f32) -> bool {
        px >= self.x && px < self.right() && py >= self.y && py < self.bottom()
    }
}

/// Integer screen-space rectangle in physical pixels (matches Win32 `RECT` / `MONITORINFO.rcWork`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ScreenRect {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

impl ScreenRect {
    pub const fn new(left: i32, top: i32, right: i32, bottom: i32) -> Self {
        Self {
            left,
            top,
            right,
            bottom,
        }
    }

    pub const fn width(&self) -> i32 {
        self.right.saturating_sub(self.left)
    }

    pub const fn height(&self) -> i32 {
        self.bottom.saturating_sub(self.top)
    }
}

/// Computed layout for a single visible candidate cell in DIPs.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CellLayout {
    /// Absolute index into `PanelSnapshot::candidates`.
    pub index: usize,
    /// Visual row within the visible window (`0..rendered_rows`).
    pub row: usize,
    /// Column index (`0..columns`).
    pub col: usize,
    /// Selection digit (`Some(1..=9)`) on the active row, `None` otherwise.
    pub digit: Option<u8>,
    /// True when this cell is the keyboard-active candidate.
    pub active: bool,
    /// Outer cell bounding box used for hit-testing.
    pub cell_rect: RectF,
    /// Rounded pill rectangle drawn behind the active/hovered candidate.
    pub pill_rect: RectF,
    /// Inner text origin and maximum drawing width inside the pill.
    pub text_rect: RectF,
}

/// Complete layout geometry of the candidate popup window in DIPs.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct PanelLayout {
    pub width: f32,
    pub height: f32,
    pub columns: usize,
    pub total_rows: usize,
    pub rendered_rows: usize,
    pub visible_row_offset: usize,
    pub active_index: usize,
    pub column_widths: Vec<f32>,
    pub cells: Vec<CellLayout>,
    pub divider_y: Option<f32>,
    pub footer_rect: Option<RectF>,
    pub footer_text_rect: Option<RectF>,
    pub annotation_text: Option<String>,
}

impl PanelLayout {
    /// Hit-test a DIP coordinate `(x, y)` inside the popup client area.
    ///
    /// Returns the absolute candidate index if the point lands on a visible cell.
    pub fn hit_test_cell(&self, x: f32, y: f32) -> Option<usize> {
        self.cells
            .iter()
            .find(|cell| cell.cell_rect.contains(x, y))
            .map(|cell| cell.index)
    }

    /// True if there are no candidates to render.
    pub fn is_empty(&self) -> bool {
        self.cells.is_empty()
    }
}

/// Format an optional [`WordAnnotation`] into a compact single-string gloss
/// (`[ipa] meaning1; meaning2`), returning `None` when disabled or empty.
pub fn format_annotation(
    annotation: Option<&WordAnnotation>,
    show_annotations: bool,
) -> Option<String> {
    if !show_annotations {
        return None;
    }
    let ann = annotation?;
    let ipa_trimmed = ann.ipa.trim();
    let ipa_formatted = if ipa_trimmed.is_empty() {
        None
    } else if ipa_trimmed.starts_with('[') && ipa_trimmed.ends_with(']') {
        Some(ipa_trimmed.to_string())
    } else {
        Some(format!("[{ipa_trimmed}]"))
    };

    let meanings: Vec<&str> = ann
        .translations
        .iter()
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .collect();
    let gloss_formatted = if meanings.is_empty() {
        None
    } else {
        Some(meanings.join("; "))
    };

    match (ipa_formatted, gloss_formatted) {
        (Some(ipa), Some(gloss)) => Some(format!("{ipa} {gloss}")),
        (Some(ipa), None) => Some(ipa),
        (None, Some(gloss)) => Some(gloss),
        (None, None) => None,
    }
}

/// Clamp grid column count to the supported `5..=9` range (`0` selects default `7`).
pub fn clamp_grid_columns(raw_columns: usize) -> usize {
    let cols = if raw_columns == 0 {
        GRID_DEFAULT_COLUMNS
    } else {
        raw_columns
    };
    cols.clamp(GRID_MIN_COLUMNS, GRID_MAX_COLUMNS)
}

pub const LIST_ROW_HEIGHT: f32 = 32.0;
pub const LIST_GUTTER: f32 = 26.0;

pub fn list_range(snapshot: &PanelSnapshot) -> std::ops::Range<usize> {
    let count = snapshot.candidates.len();
    let start =
        snapshot.active_index.min(count.saturating_sub(1)) / LIST_PAGE_SIZE * LIST_PAGE_SIZE;
    start..(start + LIST_PAGE_SIZE).min(count)
}

fn list_layout(snapshot: &PanelSnapshot, widths: &[f32], available: f32) -> PanelLayout {
    let range = list_range(snapshot);
    let widest = range
        .clone()
        .filter_map(|i| widths.get(i))
        .copied()
        .fold(0.0, f32::max);
    let width = (widest + 2.0 * (PANEL_PADDING + CELL_PADDING_X)).clamp(180.0, 640.0);
    let width = if available > 0.0 {
        width.min(available)
    } else {
        width
    };
    let inner = (width - 2.0 * PANEL_PADDING).max(0.0);
    let active_index = snapshot.active_index.min(snapshot.candidates.len() - 1);
    let cells = range
        .clone()
        .enumerate()
        .map(|(row, index)| {
            let y = PANEL_PADDING + row as f32 * LIST_ROW_HEIGHT;
            CellLayout {
                index,
                row,
                col: 0,
                digit: Some((row + 1) as u8),
                active: index == active_index,
                cell_rect: RectF::new(PANEL_PADDING, y, inner, LIST_ROW_HEIGHT),
                pill_rect: RectF::new(
                    PANEL_PADDING + LIST_GUTTER,
                    y + 1.0,
                    (inner - LIST_GUTTER).max(0.0),
                    LIST_ROW_HEIGHT - 2.0,
                ),
                text_rect: RectF::new(
                    PANEL_PADDING + CELL_PADDING_X,
                    y,
                    (inner - 2.0 * CELL_PADDING_X).max(0.0),
                    LIST_ROW_HEIGHT,
                ),
            }
        })
        .collect();
    PanelLayout {
        width,
        height: 2.0 * PANEL_PADDING + LIST_ROW_HEIGHT * range.len() as f32,
        columns: 1,
        total_rows: snapshot.candidates.len(),
        rendered_rows: range.len(),
        visible_row_offset: range.start,
        active_index,
        column_widths: vec![inner],
        cells,
        ..Default::default()
    }
}

/// Compute the full DIP layout for `snapshot` given measured cell content widths
/// (each entry corresponds to `number_gutter + word` advance width for `snapshot.candidates[i]`).
///
/// `footer_unwrapped_width` is the single-line width of the formatted annotation text
/// (ignored when annotation is hidden/empty). `footer_height_for_wrap_width` returns the
/// wrapped text height for the chosen footer text width.
pub fn compute_panel_layout(
    snapshot: &PanelSnapshot,
    cell_content_widths: &[f32],
    annotation_text: Option<String>,
    footer_unwrapped_width: f32,
    footer_height_for_wrap_width: impl FnOnce(f32) -> f32,
    max_work_width_dip: f32,
) -> PanelLayout {
    let count = snapshot.candidates.len();
    if count == 0 {
        return PanelLayout::default();
    }

    if snapshot.vertical {
        return list_layout(snapshot, cell_content_widths, max_work_width_dip);
    }
    let columns = clamp_grid_columns(snapshot.grid_columns);
    let total_rows = count.div_ceil(columns);
    let rendered_rows = if snapshot.grid_expanded {
        total_rows.min(GRID_MAX_VISIBLE_ROWS)
    } else {
        1
    };

    let active_index = snapshot.active_index.min(count - 1);
    let active_row = active_index / columns;
    let max_row_offset = total_rows.saturating_sub(rendered_rows);
    let visible_row_offset = if snapshot.grid_expanded {
        snapshot.visible_row_offset.min(max_row_offset)
    } else {
        0
    };

    let first_index = visible_row_offset * columns;
    let last_index = count.min(first_index + rendered_rows * columns);

    let cell_cap = if max_work_width_dip > 0.0 {
        let budget = (max_work_width_dip - PANEL_PADDING * 2.0) / columns as f32;
        MAX_CELL_WIDTH.min(budget).max(MIN_CELL_WIDTH)
    } else {
        MAX_CELL_WIDTH
    };

    let mut column_widths = vec![0.0_f32; columns];
    for idx in first_index..last_index {
        let col = idx % columns;
        let text_w = cell_content_widths
            .get(idx)
            .copied()
            .unwrap_or(0.0)
            .max(0.0);
        let needed = text_w + CELL_PADDING_X * 2.0 + CELL_GAP_X;
        column_widths[col] = column_widths[col].max(needed).min(cell_cap);
    }

    let grid_content_width: f32 = column_widths.iter().sum();
    let base_panel_width = (grid_content_width + PANEL_PADDING * 2.0).max(MIN_PANEL_WIDTH);

    let mut cells = Vec::with_capacity(last_index.saturating_sub(first_index));
    for row in 0..rendered_rows {
        let abs_row = visible_row_offset + row;
        let mut x = PANEL_PADDING;
        for (col, &col_w) in column_widths.iter().enumerate() {
            let index = abs_row * columns + col;
            if index >= count {
                break;
            }
            let y = PANEL_PADDING + row as f32 * ROW_HEIGHT;
            let cell_rect = RectF::new(x, y, col_w, ROW_HEIGHT);
            let active = index == active_index;
            let digit = if abs_row == active_row && col < GRID_MAX_COLUMNS {
                Some((col + 1) as u8)
            } else {
                None
            };

            let raw_text_w = cell_content_widths
                .get(index)
                .copied()
                .unwrap_or(0.0)
                .max(0.0);
            let max_pill_w = (col_w - CELL_GAP_X).max(0.0);
            let pill_w = (raw_text_w + CELL_PADDING_X * 2.0).min(max_pill_w);
            let pill_h = (ROW_HEIGHT - SELECTION_GAP_Y * 2.0).max(0.0);
            let pill_x = x + CELL_GAP_X * 0.5;
            let pill_y = y + SELECTION_GAP_Y;
            let pill_rect = RectF::new(pill_x, pill_y, pill_w, pill_h);

            let text_w = (pill_w - CELL_PADDING_X * 2.0).max(0.0);
            let text_rect = RectF::new(pill_x + CELL_PADDING_X, pill_y, text_w, pill_h);

            cells.push(CellLayout {
                index,
                row,
                col,
                digit,
                active,
                cell_rect,
                pill_rect,
                text_rect,
            });
            x += col_w;
        }
    }

    let grid_bottom = PANEL_PADDING + rendered_rows as f32 * ROW_HEIGHT;
    let footer_text = annotation_text.filter(|s| !s.is_empty());

    let (panel_width, panel_height, divider_y, footer_rect, footer_text_rect) =
        if footer_text.is_some() {
            let max_footer_w = if max_work_width_dip > 0.0 {
                MAX_FOOTER_WIDTH.min(max_work_width_dip.max(MIN_PANEL_WIDTH))
            } else {
                MAX_FOOTER_WIDTH
            };
            let desired_footer_w = footer_unwrapped_width.max(0.0) + FOOTER_PADDING_X * 2.0;
            let width = base_panel_width.max(desired_footer_w.min(max_footer_w));
            let wrap_width = (width - FOOTER_PADDING_X * 2.0).max(1.0);
            let text_h = footer_height_for_wrap_width(wrap_width).max(20.0);
            let div_y = grid_bottom + FOOTER_TOP_GAP;
            let f_y = div_y + FOOTER_DIVIDER_HEIGHT;
            let f_h = FOOTER_PADDING_TOP + text_h + FOOTER_PADDING_BOTTOM;
            let f_rect = RectF::new(0.0, f_y, width, f_h);
            let t_rect = RectF::new(
                FOOTER_PADDING_X,
                f_y + FOOTER_PADDING_TOP,
                wrap_width,
                text_h,
            );
            (width, f_y + f_h, Some(div_y), Some(f_rect), Some(t_rect))
        } else {
            (
                base_panel_width,
                grid_bottom + PANEL_PADDING,
                None,
                None,
                None,
            )
        };

    PanelLayout {
        width: panel_width,
        height: panel_height,
        columns,
        total_rows,
        rendered_rows,
        visible_row_offset,
        active_index,
        column_widths,
        cells,
        divider_y,
        footer_rect,
        footer_text_rect,
        annotation_text: footer_text,
    }
}

/// Compute the top-left screen-space pixel origin for the candidate popup window.
///
/// Places the popup below `caret` with a DPI-scaled gap, flips above `caret` if it
/// would overflow the bottom of `monitor_work_rect`, and clamps horizontally (and
/// vertically as fallback) within `monitor_work_rect`.
pub fn compute_popup_origin(
    caret: CaretRect,
    popup_w: i32,
    popup_h: i32,
    monitor_work_rect: ScreenRect,
) -> (i32, i32) {
    let scale = if caret.dpi > 0 {
        caret.dpi as f32 / 96.0
    } else {
        1.0
    };
    let gap = (CARET_GAP_DIP * scale).round() as i32;

    let below_y = caret.bottom.saturating_add(gap);
    let above_y = caret.top.saturating_sub(gap).saturating_sub(popup_h);

    let y = if below_y.saturating_add(popup_h) <= monitor_work_rect.bottom {
        below_y
    } else if above_y >= monitor_work_rect.top {
        above_y
    } else {
        let space_below = monitor_work_rect.bottom.saturating_sub(caret.bottom);
        let space_above = caret.top.saturating_sub(monitor_work_rect.top);
        if space_above > space_below {
            monitor_work_rect.top
        } else {
            monitor_work_rect
                .bottom
                .saturating_sub(popup_h)
                .max(monitor_work_rect.top)
        }
    };

    let clamped_y = y.max(monitor_work_rect.top).min(
        monitor_work_rect
            .bottom
            .saturating_sub(popup_h)
            .max(monitor_work_rect.top),
    );

    let max_x = monitor_work_rect
        .right
        .saturating_sub(popup_w)
        .max(monitor_work_rect.left);
    let clamped_x = caret.left.max(monitor_work_rect.left).min(max_x);

    (clamped_x, clamped_y)
}

#[cfg(test)]
mod tests {
    use super::*;
    use hallelujah_protocol::{CandidateItem, CandidateSource};

    fn make_candidates(n: usize) -> Vec<CandidateItem> {
        (0..n)
            .map(|i| {
                CandidateItem::new(format!("word{i}"), CandidateSource::Prefix, (n - i) as u64)
            })
            .collect()
    }

    #[test]
    fn list_hit_test_is_absolute_and_digits_restart_on_the_final_page() {
        let snapshot = PanelSnapshot {
            vertical: true,
            candidates: make_candidates(10),
            active_index: 9,
            ..Default::default()
        };
        let layout = compute_panel_layout(&snapshot, &[800.0; 10], None, 0.0, |_| 0.0, 320.0);
        assert_eq!(layout.width, 320.0);
        assert_eq!(layout.cells.len(), 2);
        assert_eq!(layout.cells[0].digit, Some(1));
        assert_eq!(layout.hit_test_cell(20.0, 50.0), Some(9));
        assert!(layout.cells[1].active);
    }

    #[test]
    fn single_row_collapsed_layout() {
        let snapshot = PanelSnapshot {
            preedit: "alg".to_string(),
            candidates: make_candidates(10),
            active_index: 1,
            grid_columns: 7,
            grid_expanded: false,
            visible_row_offset: 0,
            active_annotation: Some(WordAnnotation {
                ipa: "ˈælgərɪðəm".to_string(),
                translations: vec!["n. 算法".to_string(), "计算程序".to_string()],
            }),
            ..Default::default()
        };
        let widths = vec![60.0; 10];
        let ann = format_annotation(snapshot.active_annotation.as_ref(), true);
        assert_eq!(ann.as_deref(), Some("[ˈælgərɪðəm] n. 算法; 计算程序"));

        let layout = compute_panel_layout(&snapshot, &widths, ann, 180.0, |_| 18.0, 1920.0);
        assert_eq!(layout.columns, 7);
        assert_eq!(layout.total_rows, 2);
        assert_eq!(layout.rendered_rows, 1);
        assert_eq!(layout.visible_row_offset, 0);
        assert_eq!(layout.cells.len(), 7);
        assert!(layout.cells[1].active);
        assert_eq!(layout.cells[0].digit, Some(1));
        assert_eq!(layout.cells[6].digit, Some(7));
        assert!(layout.footer_rect.is_some());
        assert!(layout.footer_text_rect.unwrap().height >= 20.0);
        assert!(layout.divider_y.is_some());
        assert!(
            layout.width >= 7.0 * (60.0 + CELL_PADDING_X * 2.0 + CELL_GAP_X) + PANEL_PADDING * 2.0
        );
    }

    #[test]
    fn expanded_grid_caps_at_five_rows_and_scrolls() {
        // 45 candidates, 7 cols => 7 rows total; expanded shows 5 rows starting at offset 2.
        let snapshot = PanelSnapshot {
            preedit: "a".to_string(),
            candidates: make_candidates(45),
            active_index: 36, // row 5, col 1
            grid_columns: 7,
            grid_expanded: true,
            visible_row_offset: 2,
            active_annotation: None,
            ..Default::default()
        };
        let widths = vec![50.0; 45];
        let layout = compute_panel_layout(&snapshot, &widths, None, 0.0, |_| 0.0, 1920.0);

        assert_eq!(layout.total_rows, 7);
        assert_eq!(layout.rendered_rows, 5);
        assert_eq!(layout.visible_row_offset, 2);
        // Rows 2..=6: 7 + 7 + 7 + 7 + 3 = 31 visible cells.
        assert_eq!(layout.cells.len(), 31);
        assert_eq!(layout.cells.first().map(|c| c.index), Some(14));
        assert_eq!(layout.cells.last().map(|c| c.index), Some(44));

        // Only row 5 (the active row) gets digits 1..=7.
        for cell in &layout.cells {
            if cell.index / 7 == 5 {
                assert_eq!(cell.digit, Some((cell.col + 1) as u8));
            } else {
                assert_eq!(cell.digit, None);
            }
            assert_eq!(cell.active, cell.index == 36);
        }

        // Clamping offset past max_row_offset (7 - 5 = 2).
        let mut clamped_snap = snapshot.clone();
        clamped_snap.visible_row_offset = 99;
        let clamped_layout =
            compute_panel_layout(&clamped_snap, &widths, None, 0.0, |_| 0.0, 1920.0);
        assert_eq!(clamped_layout.visible_row_offset, 2);
    }

    #[test]
    fn footer_collapses_when_annotation_absent_or_hidden() {
        let snapshot = PanelSnapshot {
            preedit: "alg".to_string(),
            candidates: make_candidates(5),
            active_index: 0,
            grid_columns: 7,
            grid_expanded: false,
            visible_row_offset: 0,
            active_annotation: Some(WordAnnotation {
                ipa: "[test]".to_string(),
                translations: vec!["测试".to_string()],
            }),
            ..Default::default()
        };
        let widths = vec![50.0; 5];

        let with_footer = compute_panel_layout(
            &snapshot,
            &widths,
            format_annotation(snapshot.active_annotation.as_ref(), true),
            120.0,
            |_| 18.0,
            1920.0,
        );
        let without_footer = compute_panel_layout(
            &snapshot,
            &widths,
            format_annotation(snapshot.active_annotation.as_ref(), false),
            120.0,
            |_| 18.0,
            1920.0,
        );

        assert!(with_footer.footer_rect.is_some());
        assert!(without_footer.footer_rect.is_none());
        assert!(without_footer.divider_y.is_none());
        assert!(without_footer.height < with_footer.height);
        assert_eq!(without_footer.height, PANEL_PADDING * 2.0 + ROW_HEIGHT);

        // Blank/whitespace annotation also collapses cleanly.
        let blank_ann = WordAnnotation {
            ipa: "   ".to_string(),
            translations: vec!["".to_string(), "  ".to_string()],
        };
        assert_eq!(format_annotation(Some(&blank_ann), true), None);
        assert_eq!(
            format_annotation(
                Some(&WordAnnotation {
                    ipa: "[abc]".to_string(),
                    translations: vec![],
                }),
                true
            )
            .as_deref(),
            Some("[abc]")
        );
    }

    #[test]
    fn hit_test_returns_expected_candidate_indices() {
        let snapshot = PanelSnapshot {
            preedit: "alg".to_string(),
            candidates: make_candidates(10),
            active_index: 0,
            grid_columns: 5,
            grid_expanded: true,
            visible_row_offset: 0,
            active_annotation: None,
            ..Default::default()
        };
        let widths = vec![60.0; 10];
        let layout = compute_panel_layout(&snapshot, &widths, None, 0.0, |_| 0.0, 1920.0);

        for cell in &layout.cells {
            let cx = cell.cell_rect.x + cell.cell_rect.width * 0.5;
            let cy = cell.cell_rect.y + cell.cell_rect.height * 0.5;
            assert_eq!(layout.hit_test_cell(cx, cy), Some(cell.index));
        }
        assert_eq!(layout.hit_test_cell(-1.0, 10.0), None);
        assert_eq!(layout.hit_test_cell(10.0, -1.0), None);
        assert_eq!(layout.hit_test_cell(layout.width + 5.0, 10.0), None);
        assert_eq!(layout.hit_test_cell(10.0, layout.height + 5.0), None);
    }

    #[test]
    fn popup_origin_places_below_and_clamps_bottom_and_right() {
        let work = ScreenRect::new(0, 0, 1920, 1040);

        // Normal middle position: below caret with 6px gap at 96 DPI.
        let mid_caret = CaretRect::new(400, 300, 402, 320, 96);
        assert_eq!(compute_popup_origin(mid_caret, 320, 64, work), (400, 326));

        // Near bottom edge: flips above caret.
        let bottom_caret = CaretRect::new(400, 990, 402, 1010, 96);
        assert_eq!(
            compute_popup_origin(bottom_caret, 320, 64, work),
            (400, 990 - 6 - 64)
        );

        // Near right edge and bottom edge simultaneously: flips above and clamps right.
        let corner_caret = CaretRect::new(1800, 1000, 1802, 1020, 96);
        assert_eq!(
            compute_popup_origin(corner_caret, 320, 64, work),
            (1920 - 320, 1000 - 6 - 64)
        );

        // High DPI (144 DPI => 1.5x => 9px gap) on secondary monitor with negative X origin.
        let secondary = ScreenRect::new(-1920, 0, 0, 1040);
        let left_caret = CaretRect::new(-1950, 100, -1948, 130, 144);
        assert_eq!(
            compute_popup_origin(left_caret, 300, 80, secondary),
            (-1920, 139)
        );
    }
}
