//! Pure navigation state of the grid candidate panel.
//!
//! Exact port of hallelujahIM `CandidatePanelState.m`:
//! - candidates are laid out `columns` per row (clamped to 5..=9, default 7);
//! - the panel starts collapsed (one row); the first `Down` only expands it,
//!   later presses move the active row down, scrolling a 5-row window;
//! - `Up` moves up a row, and collapses the panel from row 0;
//! - `Left`/`Right` wrap within the active row;
//! - digits `1..=9` select the column of the active row.
//!
//! Every candidate refresh resets the state (row 0, column 0, collapsed).

/// Fewest grid columns (below this a grid is pointless).
pub const MIN_COLUMNS: usize = 5;
/// Most grid columns (digits 1-9 are the selection keys).
pub const MAX_COLUMNS: usize = 9;
/// Default grid columns.
pub const DEFAULT_COLUMNS: usize = 7;
/// Rows shown before the expanded grid starts scrolling.
pub const VISIBLE_ROWS: usize = 5;

/// Grid navigation state for `candidate_count` candidates.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GridState {
    candidate_count: usize,
    columns: usize,
    active_row: usize,
    active_column: usize,
    expanded: bool,
    visible_row_offset: usize,
}

impl Default for GridState {
    fn default() -> Self {
        Self::new(0, DEFAULT_COLUMNS)
    }
}

impl GridState {
    /// New collapsed state; `columns` is clamped to `MIN_COLUMNS..=MAX_COLUMNS`.
    pub fn new(candidate_count: usize, columns: usize) -> Self {
        Self {
            candidate_count,
            columns: columns.clamp(MIN_COLUMNS, MAX_COLUMNS),
            active_row: 0,
            active_column: 0,
            expanded: false,
            visible_row_offset: 0,
        }
    }

    /// New state with the default column count.
    pub fn with_candidates(candidate_count: usize) -> Self {
        Self::new(candidate_count, DEFAULT_COLUMNS)
    }

    /// Keep the same candidate across layout changes. In list mode a logical
    /// grid row is a whole page, so digit lookup needs no special case.
    pub(crate) fn select(&mut self, index: usize, vertical: bool) {
        let index = index.min(self.candidate_count.saturating_sub(1));
        self.active_row = index / self.columns;
        self.active_column = index % self.columns;
        self.expanded = !vertical && self.active_row > 0;
        self.clamp_visible_window();
    }

    pub(crate) fn navigate_list(&mut self, forward: bool, page: bool) {
        let index = self.selected_index();
        let step = if page { self.columns } else { 1 };
        if page
            && ((forward && self.active_row + 1 >= self.total_rows())
                || (!forward && self.active_row == 0))
        {
            return;
        }
        self.select(
            if forward {
                index.saturating_add(step)
            } else {
                index.saturating_sub(step)
            },
            true,
        );
    }

    /// Resets for a fresh candidate list, keeping the column count.
    pub fn reset(&mut self, candidate_count: usize) {
        *self = Self::new(candidate_count, self.columns);
    }

    pub fn candidate_count(&self) -> usize {
        self.candidate_count
    }

    pub fn columns(&self) -> usize {
        self.columns
    }

    pub fn visible_rows(&self) -> usize {
        VISIBLE_ROWS
    }

    pub fn active_row(&self) -> usize {
        self.active_row
    }

    pub fn active_column(&self) -> usize {
        self.active_column
    }

    pub fn is_expanded(&self) -> bool {
        self.expanded
    }

    pub fn visible_row_offset(&self) -> usize {
        self.visible_row_offset
    }

    /// Absolute index of the highlight (0 when empty).
    pub fn selected_index(&self) -> usize {
        self.active_row * self.columns + self.active_column
    }

    /// Cells in `row` (the last row may be partial).
    pub fn column_count_for_row(&self, row: usize) -> usize {
        self.candidate_count
            .saturating_sub(row * self.columns)
            .min(self.columns)
    }

    /// Total rows needed for all candidates.
    pub fn total_rows(&self) -> usize {
        self.candidate_count.div_ceil(self.columns)
    }

    /// Rows drawn: 1 when collapsed, else up to `VISIBLE_ROWS`.
    pub fn rendered_row_count(&self) -> usize {
        if !self.expanded {
            return 1;
        }
        self.total_rows().min(VISIBLE_ROWS)
    }

    /// Expands when collapsed, otherwise moves down a row.
    pub fn move_down(&mut self) {
        if self.candidate_count == 0 {
            return;
        }
        if !self.expanded {
            self.expanded = true;
            return;
        }
        if self.active_row + 1 < self.total_rows() {
            self.active_row += 1;
        }
        self.clamp_column();
        self.clamp_visible_window();
    }

    /// Collapses at row 0, otherwise moves up a row.
    pub fn move_up(&mut self) {
        if !self.expanded || self.candidate_count == 0 {
            return;
        }
        if self.active_row == 0 {
            self.expanded = false;
            self.visible_row_offset = 0;
            return;
        }
        self.active_row -= 1;
        self.clamp_column();
        self.clamp_visible_window();
    }

    /// Move by one viewport, keeping the column when the last row allows it.
    pub fn page(&mut self, forward: bool) {
        if self.candidate_count == 0 {
            return;
        }
        self.expanded = true;
        if forward {
            self.active_row = (self.active_row + VISIBLE_ROWS).min(self.total_rows() - 1);
            self.visible_row_offset = (self.visible_row_offset + VISIBLE_ROWS)
                .min(self.total_rows().saturating_sub(VISIBLE_ROWS));
        } else {
            self.active_row = self.active_row.saturating_sub(VISIBLE_ROWS);
            self.visible_row_offset = self.visible_row_offset.saturating_sub(VISIBLE_ROWS);
        }
        self.clamp_column();
        self.clamp_visible_window();
    }

    /// Cycles right within the active row.
    pub fn move_right(&mut self) {
        let columns = self.column_count_for_row(self.active_row);
        if columns == 0 {
            return;
        }
        self.active_column = (self.active_column + 1) % columns;
    }

    /// Cycles left within the active row.
    pub fn move_left(&mut self) {
        let columns = self.column_count_for_row(self.active_row);
        if columns == 0 {
            return;
        }
        self.active_column = (self.active_column + columns - 1) % columns;
    }

    /// Absolute index selected by the 1-based `digit` in the active row.
    pub fn index_for_digit(&self, digit: u32) -> Option<usize> {
        if !(1..=9).contains(&digit) {
            return None;
        }
        let column = (digit - 1) as usize;
        if column >= self.column_count_for_row(self.active_row) {
            return None;
        }
        Some(self.active_row * self.columns + column)
    }

    fn clamp_column(&mut self) {
        let columns = self.column_count_for_row(self.active_row);
        self.active_column = self.active_column.min(columns.saturating_sub(1));
    }

    fn clamp_visible_window(&mut self) {
        if self.active_row < self.visible_row_offset {
            self.visible_row_offset = self.active_row;
        } else if self.active_row >= self.visible_row_offset + VISIBLE_ROWS {
            self.visible_row_offset = self.active_row + 1 - VISIBLE_ROWS;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paging_clamps_to_partial_final_row() {
        let mut grid = GridState::new(52, 5);
        grid.move_left();
        grid.page(true);
        assert_eq!((grid.selected_index(), grid.visible_row_offset()), (29, 5));
        grid.page(true);
        assert_eq!((grid.selected_index(), grid.visible_row_offset()), (51, 6));
        assert_eq!(grid.index_for_digit(3), None);
        grid.page(false);
        grid.page(false);
        assert_eq!((grid.selected_index(), grid.visible_row_offset()), (1, 0));
    }

    #[test]
    fn columns_are_clamped() {
        assert_eq!(GridState::new(10, 2).columns(), 5);
        assert_eq!(GridState::new(10, 42).columns(), 9);
        assert_eq!(GridState::with_candidates(10).columns(), 7);
    }

    #[test]
    fn starts_collapsed_and_first_down_only_expands() {
        let mut grid = GridState::with_candidates(20);
        assert!(!grid.is_expanded());
        assert_eq!(grid.rendered_row_count(), 1);
        grid.move_down();
        assert!(grid.is_expanded());
        assert_eq!(grid.active_row(), 0);
        assert_eq!(grid.rendered_row_count(), 3);
        grid.move_down();
        assert_eq!(grid.active_row(), 1);
        assert_eq!(grid.selected_index(), 7);
    }

    #[test]
    fn up_from_row_zero_collapses() {
        let mut grid = GridState::with_candidates(20);
        grid.move_up(); // collapsed: no-op
        assert!(!grid.is_expanded());
        grid.move_down();
        grid.move_down();
        grid.move_up();
        assert_eq!(grid.active_row(), 0);
        assert!(grid.is_expanded());
        grid.move_up();
        assert!(!grid.is_expanded());
        assert_eq!(grid.visible_row_offset(), 0);
    }

    #[test]
    fn left_right_wrap_within_row() {
        let mut grid = GridState::with_candidates(10); // rows: 7 + 3
        grid.move_left();
        assert_eq!(grid.active_column(), 6);
        grid.move_right();
        assert_eq!(grid.active_column(), 0);
        grid.move_down(); // expand
        grid.move_down(); // row 1 (3 cells)
        grid.move_right();
        grid.move_right();
        grid.move_right();
        assert_eq!(grid.active_column(), 0);
        grid.move_left();
        assert_eq!(grid.active_column(), 2);
        assert_eq!(grid.selected_index(), 9);
    }

    #[test]
    fn down_clamps_column_on_partial_last_row() {
        let mut grid = GridState::with_candidates(10);
        for _ in 0..6 {
            grid.move_right();
        }
        assert_eq!(grid.active_column(), 6);
        grid.move_down();
        grid.move_down();
        assert_eq!(grid.active_row(), 1);
        assert_eq!(grid.active_column(), 2);
        grid.move_down(); // already last row
        assert_eq!(grid.active_row(), 1);
    }

    #[test]
    fn scrolling_window_follows_active_row() {
        let mut grid = GridState::new(50, 5); // 10 rows
        grid.move_down();
        for _ in 0..7 {
            grid.move_down();
        }
        assert_eq!(grid.active_row(), 7);
        assert_eq!(grid.visible_row_offset(), 3);
        assert_eq!(grid.rendered_row_count(), 5);
        for _ in 0..5 {
            grid.move_up();
        }
        assert_eq!(grid.active_row(), 2);
        assert_eq!(grid.visible_row_offset(), 2);
    }

    #[test]
    fn digits_map_to_active_row() {
        let mut grid = GridState::with_candidates(10);
        assert_eq!(grid.index_for_digit(1), Some(0));
        assert_eq!(grid.index_for_digit(7), Some(6));
        assert_eq!(grid.index_for_digit(8), None);
        assert_eq!(grid.index_for_digit(0), None);
        assert_eq!(grid.index_for_digit(10), None);
        grid.move_down();
        grid.move_down();
        assert_eq!(grid.index_for_digit(3), Some(9));
        assert_eq!(grid.index_for_digit(4), None);
    }

    #[test]
    fn empty_grid_is_inert() {
        let mut grid = GridState::with_candidates(0);
        grid.move_down();
        grid.move_right();
        grid.move_left();
        grid.move_up();
        assert!(!grid.is_expanded());
        assert_eq!(grid.selected_index(), 0);
        assert_eq!(grid.total_rows(), 0);
        assert_eq!(grid.index_for_digit(1), None);
    }

    #[test]
    fn reset_keeps_columns() {
        let mut grid = GridState::new(30, 9);
        grid.move_down();
        grid.move_down();
        grid.reset(4);
        assert_eq!(grid, GridState::new(4, 9));
    }
}
