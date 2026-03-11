use std::collections::VecDeque;

use unicode_width::UnicodeWidthChar;

use crate::cell::{Cell, CellStyle, Rgba, default_bg, default_fg};

pub struct TerminalBuffer {
    pub screen: Vec<Vec<Cell>>,
    pub scrollback: VecDeque<Vec<Cell>>,
    pub cols: usize,
    pub rows: usize,
    pub cursor_x: usize,
    pub cursor_y: usize,
    pub cur_fg: Rgba,
    pub cur_bg: Rgba,
    pub cur_style: CellStyle,
    saved_cursor: Option<(usize, usize)>,
    /// Scroll offset in lines. 0 = at bottom (following new output), >0 = scrolled up
    scroll_offset_lines: i32,
    scrollback_limit: usize,
    scroll_top: usize,
    scroll_bottom: usize,
    origin_mode: bool,
    using_alt_screen: bool,
    main_state: Option<ScreenState>,
    // Mouse tracking modes
    pub mouse_tracking: MouseTrackingMode,
    pub mouse_encoding: MouseEncoding,
    /// M2: Track modified row range for dirty detection.
    /// When first_modified_row > last_modified_row, no rows have been modified.
    pub first_modified_row: usize,
    pub last_modified_row: usize,
    // DECSET mode flags (synced to TerminalInputMapper by TerminalView)
    pub application_cursor_keys: bool,
    pub bracketed_paste: bool,
    pub focus_reporting: bool,
    pub cursor_visible: bool,
    /// Window title set by OSC 0/1/2 sequences
    pub title: Option<String>,
    /// Custom tab stops (true = tab stop at this column)
    tab_stops: Vec<bool>,
    /// Cursor shape set by DECSCUSR
    pub cursor_shape: CursorShape,
    /// Application keypad mode (DECKPAM/DECKPNM)
    pub keypad_application_mode: bool,
    /// Alternate scroll mode (DECSET 1007): scroll wheel sends arrow keys in alt screen
    pub alternate_scroll: bool,
}

/// Mouse tracking mode (DECSET 1000/1002/1003)
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum MouseTrackingMode {
    #[default]
    None,
    /// X10 compatibility mode - report button press only
    X10,
    /// Highlight tracking mode (DECSET 1001)
    Highlight,
    /// Normal tracking - report button press and release
    Normal,
    /// Button-event tracking - report button motion while pressed
    ButtonEvent,
    /// Any-event tracking - report all motion
    AnyEvent,
}

/// Cursor shape set by DECSCUSR (CSI Ps SP q)
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CursorShape {
    /// Default cursor (typically blinking block)
    #[default]
    Default,
    /// Blinking block cursor
    BlinkingBlock,
    /// Steady (non-blinking) block cursor
    SteadyBlock,
    /// Blinking underline cursor
    BlinkingUnderline,
    /// Steady underline cursor
    SteadyUnderline,
    /// Blinking bar (beam) cursor
    BlinkingBar,
    /// Steady bar (beam) cursor
    SteadyBar,
}

/// Mouse encoding format (DECSET 1005/1006/1015)
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum MouseEncoding {
    #[default]
    X10,
    /// UTF-8 encoding (1005)
    Utf8,
    /// SGR encoding (1006) - recommended, no coordinate limits
    Sgr,
    /// URXVT encoding (1015)
    Urxvt,
}

struct ScreenState {
    screen: Vec<Vec<Cell>>,
    cursor_x: usize,
    cursor_y: usize,
    cur_fg: Rgba,
    cur_bg: Rgba,
    cur_style: CellStyle,
    saved_cursor: Option<(usize, usize)>,
    scroll_offset_lines: i32,
    scroll_top: usize,
    scroll_bottom: usize,
    origin_mode: bool,
}

impl TerminalBuffer {
    pub fn new(cols: usize, rows: usize) -> Self {
        let cols = cols.max(1);
        let rows = rows.max(1);
        let screen = vec![vec![Cell::default(); cols]; rows];
        Self {
            screen,
            scrollback: VecDeque::new(),
            cols,
            rows,
            cursor_x: 0,
            cursor_y: 0,
            cur_fg: default_fg(),
            cur_bg: default_bg(),
            cur_style: CellStyle::default(),
            saved_cursor: None,
            scroll_offset_lines: 0,
            scrollback_limit: 10_000,
            scroll_top: 0,
            scroll_bottom: rows.saturating_sub(1),
            origin_mode: false,
            using_alt_screen: false,
            main_state: None,
            mouse_tracking: MouseTrackingMode::None,
            mouse_encoding: MouseEncoding::X10,
            // M2: Track modified row range (first > last means "no modifications")
            first_modified_row: usize::MAX,
            last_modified_row: 0,
            application_cursor_keys: false,
            bracketed_paste: false,
            focus_reporting: false,
            cursor_visible: true,
            title: None,
            tab_stops: Self::default_tab_stops(cols),
            cursor_shape: CursorShape::Default,
            keypad_application_mode: false,
            alternate_scroll: false,
        }
    }

    /// Generate default tab stops (every 8 columns).
    fn default_tab_stops(cols: usize) -> Vec<bool> {
        (0..cols).map(|c| c > 0 && c % 8 == 0).collect()
    }

    /// Set a tab stop at the current cursor column (HTS / ESC H).
    pub fn set_tab_stop(&mut self) {
        if self.cursor_x < self.tab_stops.len() {
            self.tab_stops[self.cursor_x] = true;
        }
    }

    /// Clear tab stop(s) (TBC / CSI g).
    /// mode 0: clear at current cursor position; mode 3: clear all.
    pub fn clear_tab_stop(&mut self, mode: u16) {
        match mode {
            0 => {
                if self.cursor_x < self.tab_stops.len() {
                    self.tab_stops[self.cursor_x] = false;
                }
            }
            3 => {
                for stop in &mut self.tab_stops {
                    *stop = false;
                }
            }
            _ => {}
        }
    }

    /// Advance cursor to the next tab stop (or end of line).
    pub fn advance_to_next_tab_stop(&mut self) {
        let start = self.cursor_x + 1;
        for col in start..self.cols {
            if col < self.tab_stops.len() && self.tab_stops[col] {
                self.cursor_x = col;
                return;
            }
        }
        // No tab stop found -- move to last column
        self.cursor_x = self.cols.saturating_sub(1);
    }

    /// Track that a row was modified (expands the dirty range).
    #[inline]
    fn track_modified_row(&mut self, row: usize) {
        if row < self.first_modified_row {
            self.first_modified_row = row;
        }
        if row > self.last_modified_row || self.last_modified_row == 0 {
            self.last_modified_row = row;
        }
    }

    /// Track that all rows were modified (bulk operation).
    #[inline]
    fn track_all_modified(&mut self) {
        self.first_modified_row = 0;
        self.last_modified_row = self.rows.saturating_sub(1);
    }

    /// Reset the dirty tracking range (called after mark_buffer_modified consumes it).
    pub fn reset_modified_tracking(&mut self) {
        self.first_modified_row = usize::MAX;
        self.last_modified_row = 0;
    }

    /// Set mouse tracking mode
    pub fn set_mouse_tracking(&mut self, mode: MouseTrackingMode) {
        self.mouse_tracking = mode;
    }

    /// Set mouse encoding format
    pub fn set_mouse_encoding(&mut self, encoding: MouseEncoding) {
        self.mouse_encoding = encoding;
    }

    /// Check if mouse tracking is enabled
    pub fn is_mouse_tracking_enabled(&self) -> bool {
        self.mouse_tracking != MouseTrackingMode::None
    }

    /// Set DECCKM application cursor keys mode (DECSET 1)
    pub fn set_application_cursor_keys(&mut self, enabled: bool) {
        self.application_cursor_keys = enabled;
    }

    /// Set bracketed paste mode (DECSET 2004)
    pub fn set_bracketed_paste(&mut self, enabled: bool) {
        self.bracketed_paste = enabled;
    }

    /// Set focus event reporting (DECSET 1004)
    pub fn set_focus_reporting(&mut self, enabled: bool) {
        self.focus_reporting = enabled;
    }

    /// Set cursor visibility (DECTCEM, DECSET 25)
    pub fn set_cursor_visible(&mut self, visible: bool) {
        self.cursor_visible = visible;
    }

    /// Set cursor shape (DECSCUSR)
    pub fn set_cursor_shape(&mut self, shape: CursorShape) {
        self.cursor_shape = shape;
    }

    /// Set application keypad mode (DECKPAM / DECKPNM)
    pub fn set_keypad_application_mode(&mut self, enabled: bool) {
        self.keypad_application_mode = enabled;
    }

    /// Set alternate scroll mode (DECSET/DECRST 1007)
    pub fn set_alternate_scroll(&mut self, enabled: bool) {
        self.alternate_scroll = enabled;
    }

    /// Check if alternate screen is active
    pub fn is_using_alt_screen(&self) -> bool {
        self.using_alt_screen
    }

    /// Full reset (RIS): clear screen, reset cursor, colors, scroll region, modes.
    pub fn reset_to_initial_state(&mut self) {
        let blank = Cell::default();
        for row in &mut self.screen {
            for cell in row {
                *cell = blank.clone();
            }
        }
        self.cursor_x = 0;
        self.cursor_y = 0;
        self.cur_fg = default_fg();
        self.cur_bg = default_bg();
        self.cur_style = CellStyle::default();
        self.saved_cursor = None;
        self.scroll_top = 0;
        self.scroll_bottom = self.rows.saturating_sub(1);
        self.origin_mode = false;
        self.mouse_tracking = MouseTrackingMode::None;
        self.mouse_encoding = MouseEncoding::X10;
        self.application_cursor_keys = false;
        self.bracketed_paste = false;
        self.focus_reporting = false;
        self.cursor_visible = true;
        self.title = None;
        self.tab_stops = Self::default_tab_stops(self.cols);
        self.cursor_shape = CursorShape::Default;
        self.keypad_application_mode = false;
        self.alternate_scroll = false;
        self.track_all_modified();
    }

    /// Clear scrollback buffer and clamp scroll offset.
    pub fn clear_scrollback(&mut self) {
        self.scrollback.clear();
        self.scroll_offset_lines = 0;
    }

    /// Get current scroll offset. 0 = at bottom (following), >0 = scrolled up
    pub fn scroll_offset_lines(&self) -> i32 {
        self.scroll_offset_lines
    }

    pub fn scrollback_limit(&self) -> usize {
        self.scrollback_limit
    }

    /// Maximum scrollable lines (scrollback buffer size)
    fn max_scrollback_offset(&self) -> usize {
        self.scrollback.len()
    }

    /// Maximum viewport offset in lines
    pub fn max_viewport_offset(&self) -> usize {
        if self.using_alt_screen {
            0
        } else {
            self.scrollback.len()
        }
    }

    /// Reset viewport to follow new output (scroll to bottom)
    pub fn reset_viewport(&mut self) {
        if self.using_alt_screen {
            self.scroll_offset_lines = 0;
            return;
        }
        self.scroll_offset_lines = 0;
    }

    /// Scroll viewport by delta lines. Positive = scroll up (show older content)
    pub fn scroll_viewport(&mut self, delta_lines: isize) {
        if delta_lines == 0 {
            return;
        }

        let max = self.max_viewport_offset() as i32;
        let delta_i32 = delta_lines as i32;
        let new_offset = self.scroll_offset_lines + delta_i32;

        if new_offset < 0 {
            self.scroll_offset_lines = 0;
        } else {
            self.scroll_offset_lines = new_offset.min(max);
        }
    }

    pub fn viewport_lines(&self) -> Vec<&[Cell]> {
        if self.using_alt_screen {
            return self.screen.iter().map(|r| r.as_slice()).collect();
        }

        let offset = self.scroll_offset_lines as usize;
        let total = self.scrollback.len() + self.rows;
        let end = total.saturating_sub(offset);
        let start = end.saturating_sub(self.rows);

        let mut out = Vec::with_capacity(self.rows);
        for i in start..end {
            if i < self.scrollback.len() {
                out.push(self.scrollback[i].as_slice());
            } else {
                let j = i - self.scrollback.len();
                out.push(self.screen[j].as_slice());
            }
        }
        out
    }

    pub fn put_char(&mut self, c: char) {
        if self.cursor_y >= self.rows {
            self.cursor_y = self.rows.saturating_sub(1);
        }

        // Determine character width (0, 1, or 2 columns).
        // unicode_width returns None for some emoji/symbols; default those to width 2.
        let char_width = match c.width() {
            Some(w) => w,
            None => {
                // Emoji / pictographic / miscellaneous symbols -> default width 2
                if is_likely_wide_emoji(c) { 2 } else { 0 }
            }
        };

        // Zero-width characters (combining marks, ZWJ, variation selectors):
        // Append to the previous cell instead of dropping.
        if char_width == 0 {
            if self.cursor_x > 0 && self.cursor_y < self.rows {
                let prev_x = self.cursor_x - 1;
                // If prev cell is a continuation, attach to the cell before it
                let attach_x = if self.screen[self.cursor_y][prev_x].is_continuation && prev_x > 0 {
                    prev_x - 1
                } else {
                    prev_x
                };
                self.screen[self.cursor_y][attach_x].append_combining(c);
                self.track_modified_row(self.cursor_y);
            }
            return;
        }

        // Check if we need to wrap
        if self.cursor_x + char_width > self.cols {
            // Auto-wrap: CR+LF
            self.cursor_x = 0;
            self.linefeed();
        }

        if self.cursor_y < self.rows && self.cursor_x < self.cols {
            // Wide-character overwrite cleanup:
            // If we're overwriting a continuation cell, clear the base cell before it
            if self.screen[self.cursor_y][self.cursor_x].is_continuation && self.cursor_x > 0 {
                self.screen[self.cursor_y][self.cursor_x - 1] = self.blank_cell();
            }
            // If we're overwriting the base of a wide char, clear its continuation
            if !self.screen[self.cursor_y][self.cursor_x].is_continuation
                && self.cursor_x + 1 < self.cols
                && self.screen[self.cursor_y][self.cursor_x + 1].is_continuation
            {
                self.screen[self.cursor_y][self.cursor_x + 1] = self.blank_cell();
            }
            // For wide chars occupying cursor_x+1: if that cell is a wide char base, clear its continuation
            if char_width == 2 && self.cursor_x + 1 < self.cols {
                if self.screen[self.cursor_y][self.cursor_x + 1].is_continuation
                    && self.cursor_x > 0
                {
                    // cursor_x+1 is continuation of something before cursor_x -- already handled above
                } else if !self.screen[self.cursor_y][self.cursor_x + 1].is_continuation
                    && self.cursor_x + 2 < self.cols
                    && self.screen[self.cursor_y][self.cursor_x + 2].is_continuation
                {
                    self.screen[self.cursor_y][self.cursor_x + 2] = self.blank_cell();
                }
            }

            // Place the main character
            self.screen[self.cursor_y][self.cursor_x] = Cell {
                character: String::from(c),
                fg: self.cur_fg,
                bg: self.cur_bg,
                style: self.cur_style,
                is_continuation: false,
            };
            // M2: Track last modified line
            self.track_modified_row(self.cursor_y);
            self.cursor_x += 1;

            // For wide characters (CJK, etc.), place a continuation placeholder in the next cell
            if char_width == 2 && self.cursor_x < self.cols {
                self.screen[self.cursor_y][self.cursor_x] =
                    Cell::continuation(self.cur_fg, self.cur_bg, self.cur_style);
                self.track_modified_row(self.cursor_y);
                self.cursor_x += 1;
            }
        }
    }

    pub fn move_up(&mut self, n: usize) {
        self.cursor_y = self.cursor_y.saturating_sub(n);
    }

    pub fn move_down(&mut self, n: usize) {
        self.cursor_y = (self.cursor_y + n).min(self.rows.saturating_sub(1));
    }

    pub fn move_left(&mut self, n: usize) {
        self.cursor_x = self.cursor_x.saturating_sub(n);
    }

    pub fn move_right(&mut self, n: usize) {
        self.cursor_x = (self.cursor_x + n).min(self.cols.saturating_sub(1));
    }

    pub fn set_cursor(&mut self, x: usize, y: usize) {
        self.cursor_x = x.min(self.cols.saturating_sub(1));
        self.cursor_y = y.min(self.rows.saturating_sub(1));
    }

    pub fn save_cursor(&mut self) {
        self.saved_cursor = Some((self.cursor_x, self.cursor_y));
    }

    pub fn restore_cursor(&mut self) {
        if let Some((x, y)) = self.saved_cursor {
            self.set_cursor(x, y);
        }
    }

    pub fn set_column_1_based(&mut self, col: u16) {
        let col0 = (col.max(1) - 1) as usize;
        self.set_cursor(col0, self.cursor_y);
    }

    pub fn set_row_1_based(&mut self, row: u16) {
        let row0 = (row.max(1) - 1) as usize;
        self.set_cursor(self.cursor_x, row0);
    }

    pub fn erase_display(&mut self, mode: u16) {
        let blank = self.blank_cell();
        match mode {
            0 => {
                // Erase from cursor to end of screen
                if self.cursor_y < self.rows {
                    // Clear from cursor to end of current line
                    for x in self.cursor_x..self.cols {
                        self.screen[self.cursor_y][x] = blank.clone();
                    }
                    self.track_modified_row(self.cursor_y);
                    // Clear all lines below cursor
                    for y in (self.cursor_y + 1)..self.rows {
                        for x in 0..self.cols {
                            self.screen[y][x] = blank.clone();
                        }
                        self.track_modified_row(y);
                    }
                }
            }
            1 => {
                // Erase from start of screen to cursor
                if self.cursor_y < self.rows {
                    // Clear all lines above cursor
                    for y in 0..self.cursor_y {
                        for x in 0..self.cols {
                            self.screen[y][x] = blank.clone();
                        }
                        self.track_modified_row(y);
                    }
                    // Clear from start of current line to cursor (inclusive)
                    let end = self.cursor_x.min(self.cols.saturating_sub(1));
                    for x in 0..=end {
                        self.screen[self.cursor_y][x] = blank.clone();
                    }
                    self.track_modified_row(self.cursor_y);
                }
            }
            2 | 3 => {
                for row in &mut self.screen {
                    for cell in row {
                        *cell = blank.clone();
                    }
                }
                // M2: Mark all screen lines dirty
                self.track_all_modified();
                if mode == 3 && !self.using_alt_screen {
                    self.scrollback.clear();
                    self.scroll_offset_lines = 0;
                }
            }
            _ => {}
        }
    }

    pub fn erase_line(&mut self, mode: u16) {
        if self.cursor_y >= self.rows {
            return;
        }

        let blank = self.blank_cell();
        let row = &mut self.screen[self.cursor_y];
        match mode {
            0 => {
                for x in self.cursor_x..self.cols {
                    row[x] = blank.clone();
                }
            }
            1 => {
                let end = self.cursor_x.min(self.cols.saturating_sub(1));
                for x in 0..=end {
                    row[x] = blank.clone();
                }
            }
            2 => {
                for x in 0..self.cols {
                    row[x] = blank.clone();
                }
            }
            _ => {}
        }
        // M2: Track last modified line
        self.track_modified_row(self.cursor_y);
    }

    pub fn resize(&mut self, cols: usize, rows: usize) {
        let cols = cols.max(1);
        let rows = rows.max(1);
        let old_cols = self.cols;
        let old_rows = self.rows;

        if self.using_alt_screen {
            // Keep main buffer in sync so exiting alt doesn't restore a mismatched grid.
            let removed_main = if let Some(main) = &mut self.main_state {
                Self::resize_screen_collect(
                    &mut main.screen,
                    &mut main.cursor_x,
                    &mut main.cursor_y,
                    &mut main.saved_cursor,
                    old_cols,
                    old_rows,
                    cols,
                    rows,
                )
            } else {
                Vec::new()
            };

            for row in removed_main {
                self.push_scrollback(row);
            }

            let max_scrollback = self.max_scrollback_offset() as i32;
            if let Some(main) = &mut self.main_state {
                main.scroll_offset_lines = main.scroll_offset_lines.min(max_scrollback);
                main.scroll_top = main.scroll_top.min(rows.saturating_sub(1));
                main.scroll_bottom = main.scroll_bottom.min(rows.saturating_sub(1));
                if main.scroll_top >= main.scroll_bottom {
                    main.scroll_top = 0;
                    main.scroll_bottom = rows.saturating_sub(1);
                }
            }

            self.resize_scrollback_cols(old_cols, cols);

            let _ = Self::resize_screen_collect(
                &mut self.screen,
                &mut self.cursor_x,
                &mut self.cursor_y,
                &mut self.saved_cursor,
                old_cols,
                old_rows,
                cols,
                rows,
            );

            self.cols = cols;
            self.rows = rows;
            self.scroll_top = self.scroll_top.min(rows.saturating_sub(1));
            self.scroll_bottom = self.scroll_bottom.min(rows.saturating_sub(1));
            if self.scroll_top >= self.scroll_bottom {
                self.scroll_top = 0;
                self.scroll_bottom = rows.saturating_sub(1);
            }
            self.scroll_offset_lines = 0;
            return;
        }

        let removed = Self::resize_screen_collect(
            &mut self.screen,
            &mut self.cursor_x,
            &mut self.cursor_y,
            &mut self.saved_cursor,
            old_cols,
            old_rows,
            cols,
            rows,
        );

        for row in removed {
            self.push_scrollback(row);
        }

        self.resize_scrollback_cols(old_cols, cols);

        self.cols = cols;
        self.rows = rows;
        self.scroll_top = self.scroll_top.min(rows.saturating_sub(1));
        self.scroll_bottom = self.scroll_bottom.min(rows.saturating_sub(1));
        if self.scroll_top >= self.scroll_bottom {
            self.scroll_top = 0;
            self.scroll_bottom = rows.saturating_sub(1);
        }
        let max_offset = self.max_viewport_offset() as i32;
        self.scroll_offset_lines = self.scroll_offset_lines.min(max_offset);

        // Grow or shrink tab stops to match new column count
        self.tab_stops.resize(cols, false);
        // Ensure default tab stops for new columns
        for c in old_cols..cols {
            if c > 0 && c % 8 == 0 {
                self.tab_stops[c] = true;
            }
        }
    }

    fn resize_scrollback_cols(&mut self, old_cols: usize, new_cols: usize) {
        if new_cols == old_cols {
            return;
        }
        for row in &mut self.scrollback {
            if new_cols < old_cols {
                row.truncate(new_cols);
            } else {
                row.extend((0..(new_cols - old_cols)).map(|_| Cell::default()));
            }
        }
    }

    fn resize_screen_collect(
        screen: &mut Vec<Vec<Cell>>,
        cursor_x: &mut usize,
        cursor_y: &mut usize,
        saved_cursor: &mut Option<(usize, usize)>,
        old_cols: usize,
        old_rows: usize,
        new_cols: usize,
        new_rows: usize,
    ) -> Vec<Vec<Cell>> {
        let mut removed_rows = Vec::new();

        if new_rows < old_rows {
            let removed = old_rows - new_rows;
            for _ in 0..removed {
                if screen.is_empty() {
                    break;
                }
                removed_rows.push(screen.remove(0));
            }
            *cursor_y = cursor_y.saturating_sub(removed);
            if let Some((x, y)) = *saved_cursor {
                *saved_cursor = Some((x, y.saturating_sub(removed)));
            }
        } else if new_rows > old_rows {
            screen.extend((0..(new_rows - old_rows)).map(|_| vec![Cell::default(); old_cols]));
        }

        if new_cols != old_cols {
            for row in screen.iter_mut() {
                if new_cols < old_cols {
                    row.truncate(new_cols);
                } else {
                    row.extend((0..(new_cols - old_cols)).map(|_| Cell::default()));
                }
            }
        }

        *cursor_x = (*cursor_x).min(new_cols.saturating_sub(1));
        *cursor_y = (*cursor_y).min(new_rows.saturating_sub(1));
        if let Some((x, y)) = *saved_cursor {
            *saved_cursor = Some((
                x.min(new_cols.saturating_sub(1)),
                y.min(new_rows.saturating_sub(1)),
            ));
        }

        removed_rows
    }

    pub fn carriage_return(&mut self) {
        self.cursor_x = 0;
    }

    pub fn linefeed(&mut self) {
        if self.cursor_y == self.scroll_bottom {
            self.scroll_region_up(1);
            self.cursor_y = self.scroll_bottom.min(self.rows.saturating_sub(1));
            return;
        }

        self.cursor_y = (self.cursor_y + 1).min(self.rows.saturating_sub(1));
    }

    pub fn newline(&mut self) {
        self.carriage_return();
        self.linefeed();
    }

    fn blank_cell(&self) -> Cell {
        Cell {
            character: String::from(' '),
            fg: self.cur_fg,
            bg: self.cur_bg,
            style: self.cur_style,
            is_continuation: false,
        }
    }

    pub fn insert_chars(&mut self, n: usize) {
        if self.cursor_y >= self.rows || self.cursor_x >= self.cols {
            return;
        }
        let n = n.min(self.cols - self.cursor_x);
        let blank = self.blank_cell();
        let row = &mut self.screen[self.cursor_y];
        for _ in 0..n {
            row.insert(self.cursor_x, blank.clone());
            row.truncate(self.cols);
        }
        // M2: Track last modified line
        self.track_modified_row(self.cursor_y);
    }

    pub fn delete_chars(&mut self, n: usize) {
        if self.cursor_y >= self.rows || self.cursor_x >= self.cols {
            return;
        }
        let n = n.min(self.cols - self.cursor_x);
        let blank = self.blank_cell();
        let row = &mut self.screen[self.cursor_y];
        for _ in 0..n {
            row.remove(self.cursor_x);
            row.push(blank.clone());
        }
        // M2: Track last modified line
        self.track_modified_row(self.cursor_y);
    }

    pub fn erase_chars(&mut self, n: usize) {
        if self.cursor_y >= self.rows || self.cursor_x >= self.cols {
            return;
        }
        let end = (self.cursor_x + n).min(self.cols);
        let blank = self.blank_cell();
        let row = &mut self.screen[self.cursor_y];
        for x in self.cursor_x..end {
            row[x] = blank.clone();
        }
        // M2: Track last modified line
        self.track_modified_row(self.cursor_y);
    }

    pub fn scroll_down(&mut self, n: usize) {
        self.scroll_region_down(n);
    }

    pub fn reverse_index(&mut self) {
        if self.cursor_y == self.scroll_top {
            self.scroll_region_down(1);
        } else {
            self.cursor_y = self.cursor_y.saturating_sub(1);
        }
    }

    pub fn set_scroll_region_1_based(&mut self, top: u16, bottom: u16) {
        let top0 = (top.max(1) - 1) as usize;
        let bottom0 = (if bottom == 0 {
            self.rows as u16
        } else {
            bottom
        })
        .max(1) as usize
            - 1;

        if top0 >= self.rows || bottom0 >= self.rows || top0 >= bottom0 {
            self.scroll_top = 0;
            self.scroll_bottom = self.rows.saturating_sub(1);
        } else {
            self.scroll_top = top0;
            self.scroll_bottom = bottom0;
        }

        // When origin mode is set, (1,1) maps to the top-left of the scroll region.
        if self.origin_mode {
            self.set_cursor(0, self.scroll_top);
        } else {
            self.set_cursor(0, 0);
        }
    }

    pub fn set_origin_mode(&mut self, enabled: bool) {
        self.origin_mode = enabled;
        if enabled {
            self.set_cursor(0, self.scroll_top);
        } else {
            self.set_cursor(0, 0);
        }
    }

    pub fn cup_with_origin(&mut self, col0: usize, row0: usize) {
        if self.origin_mode {
            let max_row = self.scroll_bottom.saturating_sub(self.scroll_top);
            let y = self.scroll_top + row0.min(max_row);
            self.set_cursor(col0, y);
        } else {
            self.set_cursor(col0, row0);
        }
    }

    pub fn insert_lines(&mut self, n: usize) {
        if self.cursor_y < self.scroll_top || self.cursor_y > self.scroll_bottom {
            return;
        }
        let height = self.scroll_bottom - self.scroll_top + 1;
        let n = n.min(height);
        let blank = self.blank_cell();

        for _ in 0..n {
            self.screen.remove(self.scroll_bottom);
            self.screen
                .insert(self.cursor_y, vec![blank.clone(); self.cols]);
        }
        // M2: Bulk operation affects multiple lines
        self.track_all_modified();
    }

    pub fn delete_lines(&mut self, n: usize) {
        if self.cursor_y < self.scroll_top || self.cursor_y > self.scroll_bottom {
            return;
        }
        let height = self.scroll_bottom - self.scroll_top + 1;
        let n = n.min(height);
        let blank = self.blank_cell();

        for _ in 0..n {
            self.screen.remove(self.cursor_y);
            self.screen
                .insert(self.scroll_bottom, vec![blank.clone(); self.cols]);
        }
        // M2: Bulk operation affects multiple lines
        self.track_all_modified();
    }

    fn push_scrollback(&mut self, row: Vec<Cell>) {
        self.scrollback.push_back(row);
        while self.scrollback.len() > self.scrollback_limit {
            self.scrollback.pop_front();
        }
        // Clamp offset to new max
        let max_offset = self.max_scrollback_offset() as i32;
        self.scroll_offset_lines = self.scroll_offset_lines.min(max_offset);
    }

    #[allow(dead_code)]
    fn scroll_up(&mut self) {
        self.scroll_region_up(1);
    }

    pub(crate) fn scroll_region_up(&mut self, n: usize) {
        if self.rows == 0 {
            return;
        }

        let top = self.scroll_top.min(self.rows.saturating_sub(1));
        let bottom = self.scroll_bottom.min(self.rows.saturating_sub(1));
        if top >= bottom {
            return;
        }

        for _ in 0..n {
            let removed = self.screen.remove(top);
            if !self.using_alt_screen && top == 0 {
                self.push_scrollback(removed);
                // If user has scrolled up (offset > 0), maintain their view position
                // by increasing offset to account for the new line in scrollback
                if self.scroll_offset_lines > 0 {
                    let max_offset = self.max_scrollback_offset() as i32;
                    self.scroll_offset_lines = (self.scroll_offset_lines + 1).min(max_offset);
                }
                // If offset == 0, stay at bottom (follow new output)
            }
            self.screen
                .insert(bottom, vec![self.blank_cell(); self.cols]);
        }
        // M2: Bulk operation affects multiple lines
        self.track_all_modified();
    }

    fn scroll_region_down(&mut self, n: usize) {
        if self.rows == 0 {
            return;
        }

        let top = self.scroll_top.min(self.rows.saturating_sub(1));
        let bottom = self.scroll_bottom.min(self.rows.saturating_sub(1));
        if top >= bottom {
            return;
        }

        for _ in 0..n {
            self.screen.remove(bottom);
            self.screen.insert(top, vec![self.blank_cell(); self.cols]);
        }
        // M2: Bulk operation affects multiple lines
        self.track_all_modified();
    }

    pub fn enter_alt_screen(&mut self) {
        if self.using_alt_screen {
            return;
        }

        self.main_state = Some(ScreenState {
            screen: std::mem::replace(
                &mut self.screen,
                vec![vec![Cell::default(); self.cols]; self.rows],
            ),
            cursor_x: self.cursor_x,
            cursor_y: self.cursor_y,
            cur_fg: self.cur_fg,
            cur_bg: self.cur_bg,
            cur_style: self.cur_style,
            saved_cursor: self.saved_cursor,
            scroll_offset_lines: self.scroll_offset_lines,
            scroll_top: self.scroll_top,
            scroll_bottom: self.scroll_bottom,
            origin_mode: self.origin_mode,
        });

        self.cursor_x = 0;
        self.cursor_y = 0;
        self.saved_cursor = None;
        self.scroll_offset_lines = 0;
        self.scroll_top = 0;
        self.scroll_bottom = self.rows.saturating_sub(1);
        self.origin_mode = false;
        self.using_alt_screen = true;
        self.track_all_modified();
    }

    /// Extract the last `n` non-empty text lines from the screen buffer.
    /// Each line is built by concatenating Cell.character values (already decoded,
    /// no ANSI stripping needed) and trimming trailing whitespace.
    pub fn extract_text_lines(&self, n: usize) -> Vec<String> {
        let mut result: Vec<String> = Vec::new();
        // Walk screen rows bottom-to-top, collect non-empty lines
        for row in self.screen.iter().rev() {
            let line: String = row
                .iter()
                .filter(|c| !c.is_continuation)
                .map(|c| c.character.as_str())
                .collect::<String>();
            let trimmed = line.trim_end().to_string();
            if !trimmed.is_empty() {
                result.push(trimmed);
            }
            if result.len() >= n {
                break;
            }
        }
        result.reverse();
        result
    }

    pub fn exit_alt_screen(&mut self) {
        if !self.using_alt_screen {
            return;
        }
        let Some(main) = self.main_state.take() else {
            self.using_alt_screen = false;
            return;
        };

        self.screen = main.screen;
        self.cursor_x = main.cursor_x;
        self.cursor_y = main.cursor_y;
        self.cur_fg = main.cur_fg;
        self.cur_bg = main.cur_bg;
        self.cur_style = main.cur_style;
        self.saved_cursor = main.saved_cursor;
        let max_offset = self.max_scrollback_offset() as i32;
        self.scroll_offset_lines = main.scroll_offset_lines.min(max_offset);
        self.scroll_top = main.scroll_top.min(self.rows.saturating_sub(1));
        self.scroll_bottom = main.scroll_bottom.min(self.rows.saturating_sub(1));
        self.origin_mode = main.origin_mode;
        if self.scroll_top >= self.scroll_bottom {
            self.scroll_top = 0;
            self.scroll_bottom = self.rows.saturating_sub(1);
        }
        self.using_alt_screen = false;
        self.track_all_modified();
    }
}

/// Heuristic: is this codepoint likely a wide emoji when `unicode_width` returns `None`?
///
/// Covers the major emoji blocks plus miscellaneous symbols that terminals
/// conventionally render at double width. ZWJ (U+200D) and variation selectors
/// are intentionally excluded -- they should be treated as zero-width combiners.
#[inline]
fn is_likely_wide_emoji(c: char) -> bool {
    let cp = c as u32;
    // Miscellaneous Symbols and Pictographs + Emoticons + Transport/Map + Supplemental
    (0x1F300..=0x1F9FF).contains(&cp)
    // Symbols and Pictographs Extended-A
    || (0x1FA00..=0x1FA6F).contains(&cp)
    || (0x1FA70..=0x1FAFF).contains(&cp)
    // Dingbats
    || (0x2700..=0x27BF).contains(&cp)
    // Miscellaneous Symbols
    || (0x2600..=0x26FF).contains(&cp)
    // Regional indicator symbols (flag sequences)
    || (0x1F1E0..=0x1F1FF).contains(&cp)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_buffer(rows: usize, cols: usize) -> TerminalBuffer {
        TerminalBuffer::new(cols, rows)
    }

    #[test]
    fn test_scrollback_limit_enforced() {
        let mut buf = make_buffer(2, 10);
        // Use a small limit for testing
        buf.scrollback_limit = 5;

        // Push 10 lines through scrollback by scrolling up
        for i in 0..10 {
            let row: Vec<Cell> = (0..10)
                .map(|_| {
                    let mut c = Cell::default();
                    c.character = String::from(char::from(b'A' + (i as u8 % 26)));
                    c
                })
                .collect();
            buf.push_scrollback(row);
        }

        // Should be capped at 5
        assert_eq!(buf.scrollback.len(), 5);
        // Oldest lines should have been dropped -- first remaining is line 5
        assert_eq!(buf.scrollback[0][0].character, "F");
    }

    #[test]
    fn test_clear_scrollback() {
        let mut buf = make_buffer(2, 10);
        for _ in 0..5 {
            buf.push_scrollback(vec![Cell::default(); 10]);
        }
        buf.scroll_offset_lines = 3;

        buf.clear_scrollback();
        assert!(buf.scrollback.is_empty());
        assert_eq!(buf.scroll_offset_lines, 0);
    }

    #[test]
    fn test_bce_insert_delete_lines() {
        let mut buf = make_buffer(4, 10);
        let red = Rgba { r: 1.0, g: 0.0, b: 0.0, a: 1.0 };
        buf.cur_bg = red;

        // insert_lines should use current bg for new rows
        buf.cursor_y = 1;
        buf.insert_lines(1);
        // The newly inserted row at cursor_y=1 should have red bg
        assert_eq!(buf.screen[1][0].bg, red);

        // delete_lines should also use current bg for the replacement row at bottom
        buf.delete_lines(1);
        assert_eq!(buf.screen[buf.scroll_bottom][0].bg, red);
    }

    #[test]
    fn test_saved_cursor_clamp_on_resize() {
        let mut buf = make_buffer(10, 20);
        buf.cursor_x = 15;
        buf.cursor_y = 8;
        buf.saved_cursor = Some((18, 9));

        // Shrink to 5 rows, 10 cols
        buf.resize(10, 5);

        // Saved cursor should be clamped
        let (sx, sy) = buf.saved_cursor.unwrap();
        assert!(sx < 10, "saved_cursor x={sx} should be < 10");
        assert!(sy < 5, "saved_cursor y={sy} should be < 5");
        // Active cursor also clamped
        assert!(buf.cursor_x < 10);
        assert!(buf.cursor_y < 5);
    }

    #[test]
    fn test_reset_to_initial_state() {
        let mut buf = make_buffer(4, 10);
        buf.cursor_x = 5;
        buf.cursor_y = 2;
        buf.title = Some("My Terminal".to_string());
        buf.cursor_shape = CursorShape::BlinkingBar;
        buf.keypad_application_mode = true;
        buf.alternate_scroll = true;

        buf.reset_to_initial_state();
        assert_eq!(buf.cursor_x, 0);
        assert_eq!(buf.cursor_y, 0);
        assert_eq!(buf.title, None);
        // Scroll region should be reset
        assert_eq!(buf.scroll_top, 0);
        assert_eq!(buf.scroll_bottom, 3); // rows - 1
        // New fields should be reset
        assert_eq!(buf.cursor_shape, CursorShape::Default);
        assert!(!buf.keypad_application_mode);
        assert!(!buf.alternate_scroll);
    }

    #[test]
    fn test_erase_display_mode_0() {
        // ED mode 0: erase from cursor to end of screen
        let mut buf = make_buffer(4, 10);
        // Fill screen with 'X'
        for y in 0..4 {
            for x in 0..10 {
                buf.screen[y][x].character = String::from('X');
            }
        }
        buf.cursor_x = 3;
        buf.cursor_y = 1;
        buf.erase_display(0);

        // Row 0 should be untouched
        assert_eq!(buf.screen[0][0].character, "X");
        assert_eq!(buf.screen[0][9].character, "X");
        // Row 1: cols 0-2 untouched, 3-9 erased
        assert_eq!(buf.screen[1][0].character, "X");
        assert_eq!(buf.screen[1][2].character, "X");
        assert_eq!(buf.screen[1][3].character, " ");
        assert_eq!(buf.screen[1][9].character, " ");
        // Rows 2-3 fully erased
        assert_eq!(buf.screen[2][0].character, " ");
        assert_eq!(buf.screen[3][9].character, " ");
    }

    #[test]
    fn test_erase_display_mode_1() {
        // ED mode 1: erase from start of screen to cursor
        let mut buf = make_buffer(4, 10);
        // Fill screen with 'X'
        for y in 0..4 {
            for x in 0..10 {
                buf.screen[y][x].character = String::from('X');
            }
        }
        buf.cursor_x = 5;
        buf.cursor_y = 2;
        buf.erase_display(1);

        // Row 0 fully erased
        assert_eq!(buf.screen[0][0].character, " ");
        assert_eq!(buf.screen[0][9].character, " ");
        // Row 1 fully erased
        assert_eq!(buf.screen[1][0].character, " ");
        assert_eq!(buf.screen[1][9].character, " ");
        // Row 2: cols 0-5 erased, 6-9 untouched
        assert_eq!(buf.screen[2][0].character, " ");
        assert_eq!(buf.screen[2][5].character, " ");
        assert_eq!(buf.screen[2][6].character, "X");
        assert_eq!(buf.screen[2][9].character, "X");
        // Row 3 untouched
        assert_eq!(buf.screen[3][0].character, "X");
        assert_eq!(buf.screen[3][9].character, "X");
    }

    #[test]
    fn test_cursor_shape() {
        let mut buf = make_buffer(4, 10);
        assert_eq!(buf.cursor_shape, CursorShape::Default);

        buf.set_cursor_shape(CursorShape::SteadyBar);
        assert_eq!(buf.cursor_shape, CursorShape::SteadyBar);

        buf.set_cursor_shape(CursorShape::BlinkingUnderline);
        assert_eq!(buf.cursor_shape, CursorShape::BlinkingUnderline);
    }

    #[test]
    fn test_keypad_application_mode() {
        let mut buf = make_buffer(4, 10);
        assert!(!buf.keypad_application_mode);

        buf.set_keypad_application_mode(true);
        assert!(buf.keypad_application_mode);

        buf.set_keypad_application_mode(false);
        assert!(!buf.keypad_application_mode);
    }

    #[test]
    fn test_alternate_scroll_mode() {
        let mut buf = make_buffer(4, 10);
        assert!(!buf.alternate_scroll);

        buf.set_alternate_scroll(true);
        assert!(buf.alternate_scroll);

        buf.set_alternate_scroll(false);
        assert!(!buf.alternate_scroll);
    }

    #[test]
    fn test_highlight_tracking_mode() {
        let mut buf = make_buffer(4, 10);
        assert_eq!(buf.mouse_tracking, MouseTrackingMode::None);

        buf.set_mouse_tracking(MouseTrackingMode::Highlight);
        assert_eq!(buf.mouse_tracking, MouseTrackingMode::Highlight);

        buf.set_mouse_tracking(MouseTrackingMode::None);
        assert_eq!(buf.mouse_tracking, MouseTrackingMode::None);
    }

    #[test]
    fn test_is_using_alt_screen() {
        let mut buf = make_buffer(4, 10);
        assert!(!buf.is_using_alt_screen());

        buf.enter_alt_screen();
        assert!(buf.is_using_alt_screen());

        buf.exit_alt_screen();
        assert!(!buf.is_using_alt_screen());
    }
}
