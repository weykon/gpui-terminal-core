use vte::{Params, Parser, Perform};

use crate::cell::{CellStyle, Rgba, default_bg, default_fg, rgb};
use crate::buffer::TerminalBuffer;

pub struct TerminalParser {
    parser: Parser,
}

impl TerminalParser {
    pub fn new() -> Self {
        Self {
            parser: Parser::new(),
        }
    }

    pub fn advance(&mut self, buffer: &mut TerminalBuffer, bytes: &[u8]) {
        let mut performer = TerminalPerformer { buffer };
        self.parser.advance(&mut performer, bytes);
    }
}

impl Default for TerminalParser {
    fn default() -> Self {
        Self::new()
    }
}

struct TerminalPerformer<'a> {
    buffer: &'a mut TerminalBuffer,
}

fn apply_sgr(buffer: &mut TerminalBuffer, code: u16) {
    match code {
        // Reset SGR (Select Graphic Rendition)
        0 => {
            buffer.cur_fg = default_fg();
            buffer.cur_bg = default_bg();
            buffer.cur_style = CellStyle::default();
        }
        // Style attributes
        1 => buffer.cur_style.bold = true,          // Bold
        2 => buffer.cur_style.dim = true,           // Dim/Faint
        3 => buffer.cur_style.italic = true,        // Italic (not implemented in rendering)
        4 => buffer.cur_style.underline = true,     // Underline
        5 => buffer.cur_style.blink = true,         // Blink (tracked, not animated)
        7 => buffer.cur_style.inverse = true,       // Inverse/Reverse
        9 => buffer.cur_style.strikethrough = true, // Strikethrough (not implemented)
        // Reset style attributes
        22 => { buffer.cur_style.bold = false; buffer.cur_style.dim = false; } // Normal intensity (resets both bold and dim)
        23 => buffer.cur_style.italic = false,
        24 => buffer.cur_style.underline = false,
        25 => buffer.cur_style.blink = false,       // No blink
        27 => buffer.cur_style.inverse = false,
        29 => buffer.cur_style.strikethrough = false,
        // Color attributes
        39 => buffer.cur_fg = default_fg(),
        49 => buffer.cur_bg = default_bg(),
        30..=37 => buffer.cur_fg = ansi_16_color((code - 30) as u8, false),
        40..=47 => buffer.cur_bg = ansi_16_color((code - 40) as u8, false),
        90..=97 => buffer.cur_fg = ansi_16_color((code - 90) as u8, true),
        100..=107 => buffer.cur_bg = ansi_16_color((code - 100) as u8, true),
        _ => {}
    }
}

/// Apply extended SGR from a flattened slice of params (38;5;N for 256-color, 38;2;R;G;B for truecolor)
/// Returns the number of params consumed (including the initial 38/48)
fn apply_extended_sgr_from_slice(
    buffer: &mut TerminalBuffer,
    params: &[u16],
    is_fg: bool,
) -> usize {
    if params.len() < 2 {
        return 1;
    }

    let mode = params[1];

    match mode {
        // 256-color mode: 38;5;N or 48;5;N
        5 => {
            if params.len() >= 3 {
                let color = ansi_256_color(params[2]);
                if is_fg {
                    buffer.cur_fg = color;
                } else {
                    buffer.cur_bg = color;
                }
            }
            3 // consumed: 38/48, 5, N
        }
        // Truecolor mode: 38;2;R;G;B or 48;2;R;G;B
        2 => {
            if params.len() >= 5 {
                let r = params[2] as u8;
                let g = params[3] as u8;
                let b = params[4] as u8;
                let color = rgb((r as u32) << 16 | (g as u32) << 8 | b as u32);
                if is_fg {
                    buffer.cur_fg = color;
                } else {
                    buffer.cur_bg = color;
                }
            }
            5 // consumed: 38/48, 2, R, G, B
        }
        _ => 1, // unknown mode, just consume the 38/48
    }
}

fn ansi_16_color(index: u8, bright: bool) -> Rgba {
    // High-visibility colors optimized for dark terminal backgrounds
    let base = match index {
        0 => 0x000000,       // Black
        1 => 0xff6b6b,       // Bright red
        2 => 0x69f0ae,       // Bright green
        3 => 0xfff176,       // Bright yellow
        4 => 0x82b1ff,       // Bright blue (directories)
        5 => 0xe040fb,       // Bright magenta
        6 => 0x84ffff,       // Bright cyan
        7 => 0xffffff,       // White
        _ => 0xffffff,
    };

    let bright_base = match index {
        0 => 0xaaaaaa,       // Light gray
        1 => 0xff8a80,       // Very bright red
        2 => 0x76ff03,       // Very bright green
        3 => 0xffff00,       // Very bright yellow
        4 => 0x448aff,       // Very bright blue
        5 => 0xff00ff,       // Very bright magenta
        6 => 0x18ffff,       // Very bright cyan
        7 => 0xffffff,       // Pure white
        _ => 0xffffff,
    };

    rgb(if bright { bright_base } else { base })
}

/// Convert 256-color index to RGBA
fn ansi_256_color(index: u16) -> Rgba {
    match index {
        // Standard 16 colors (0-15)
        0..=7 => ansi_16_color(index as u8, false),
        8..=15 => ansi_16_color((index - 8) as u8, true),
        // 216 color cube (16-231): 6x6x6 RGB - aggressively brightened for dark backgrounds
        16..=231 => {
            let idx = index - 16;
            let r = (idx / 36) as u8;
            let g = ((idx % 36) / 6) as u8;
            let b = (idx % 6) as u8;
            // Ultra bright for dark backgrounds: 0 -> 120, 1 -> 170, 2 -> 210, 3 -> 235, 4 -> 250, 5 -> 255
            let to_val = |c: u8| match c {
                0 => 120,
                1 => 170,
                2 => 210,
                3 => 235,
                4 => 250,
                5 => 255,
                _ => 255,
            };
            rgb(
                ((to_val(r) as u32) << 16)
                    | ((to_val(g) as u32) << 8)
                    | (to_val(b) as u32)
            )
        }
        // Grayscale (232-255): 24 shades from dark to light - brightened for visibility
        232..=255 => {
            let gray = 100 + (index - 232) as u8 * 7; // 100, 107, 114, ... 263 (capped at bright range)
            rgb((gray as u32) << 16 | (gray as u32) << 8 | gray as u32)
        }
        _ => rgb(0xffffff),
    }
}

impl Perform for TerminalPerformer<'_> {
    fn print(&mut self, c: char) {
        self.buffer.put_char(c);
    }

    fn execute(&mut self, byte: u8) {
        match byte {
            b'\n' => self.buffer.linefeed(),
            b'\r' => self.buffer.carriage_return(),
            0x08 => {
                // Backspace - move cursor left
                if self.buffer.cursor_x > 0 {
                    self.buffer.cursor_x -= 1;
                }
            }
            0x09 => {
                // Tab - move to next tab stop (custom or default every 8)
                self.buffer.advance_to_next_tab_stop();
            }
            0x07 => {
                // Bell - log for now (could trigger visual bell callback)
                log::debug!("Bell received");
            }
            _ => {}
        }
    }

    fn csi_dispatch(&mut self, params: &Params, intermediates: &[u8], _ignore: bool, action: char) {
        let p1 = params
            .iter()
            .next()
            .and_then(|p| p.first())
            .copied()
            .unwrap_or(0);
        let p2 = params
            .iter()
            .nth(1)
            .and_then(|p| p.first())
            .copied()
            .unwrap_or(0);

        // DECSET/DECRST private modes (e.g. alternate screen, mouse)
        if (action == 'h' || action == 'l') && intermediates == [b'?'] {
            let enable = action == 'h';
            for p in params.iter() {
                for &code in p {
                    match code {
                        // DECCKM -- application cursor keys
                        1 => {
                            self.buffer.set_application_cursor_keys(enable);
                        }
                        6 => {
                            self.buffer.set_origin_mode(enable);
                        }
                        47 | 1047 | 1049 => {
                            if enable {
                                self.buffer.enter_alt_screen();
                            } else {
                                self.buffer.exit_alt_screen();
                            }
                        }
                        // Mouse tracking modes
                        9 => {
                            // X10 mouse tracking (press only)
                            use crate::buffer::MouseTrackingMode;
                            if enable {
                                self.buffer.set_mouse_tracking(MouseTrackingMode::X10);
                            } else {
                                self.buffer.set_mouse_tracking(MouseTrackingMode::None);
                            }
                        }
                        1001 => {
                            // Highlight mouse tracking
                            use crate::buffer::MouseTrackingMode;
                            if enable {
                                self.buffer.set_mouse_tracking(MouseTrackingMode::Highlight);
                            } else {
                                self.buffer.set_mouse_tracking(MouseTrackingMode::None);
                            }
                        }
                        1000 => {
                            // Normal mouse tracking (press + release)
                            use crate::buffer::MouseTrackingMode;
                            if enable {
                                self.buffer.set_mouse_tracking(MouseTrackingMode::Normal);
                            } else {
                                self.buffer.set_mouse_tracking(MouseTrackingMode::None);
                            }
                        }
                        1002 => {
                            // Button-event mouse tracking
                            use crate::buffer::MouseTrackingMode;
                            if enable {
                                self.buffer
                                    .set_mouse_tracking(MouseTrackingMode::ButtonEvent);
                            } else {
                                self.buffer.set_mouse_tracking(MouseTrackingMode::None);
                            }
                        }
                        1003 => {
                            // Any-event mouse tracking
                            use crate::buffer::MouseTrackingMode;
                            if enable {
                                self.buffer.set_mouse_tracking(MouseTrackingMode::AnyEvent);
                            } else {
                                self.buffer.set_mouse_tracking(MouseTrackingMode::None);
                            }
                        }
                        1004 => {
                            // Focus event reporting
                            self.buffer.set_focus_reporting(enable);
                        }
                        // Mouse encoding formats
                        1005 => {
                            // UTF-8 mouse encoding
                            use crate::buffer::MouseEncoding;
                            if enable {
                                self.buffer.set_mouse_encoding(MouseEncoding::Utf8);
                            } else {
                                self.buffer.set_mouse_encoding(MouseEncoding::X10);
                            }
                        }
                        1006 => {
                            // SGR mouse encoding (recommended)
                            use crate::buffer::MouseEncoding;
                            if enable {
                                self.buffer.set_mouse_encoding(MouseEncoding::Sgr);
                            } else {
                                self.buffer.set_mouse_encoding(MouseEncoding::X10);
                            }
                        }
                        1015 => {
                            // URXVT mouse encoding
                            use crate::buffer::MouseEncoding;
                            if enable {
                                self.buffer.set_mouse_encoding(MouseEncoding::Urxvt);
                            } else {
                                self.buffer.set_mouse_encoding(MouseEncoding::X10);
                            }
                        }
                        // Alternate scroll mode
                        1007 => {
                            self.buffer.set_alternate_scroll(enable);
                        }
                        // DECTCEM -- cursor visibility
                        25 => {
                            self.buffer.set_cursor_visible(enable);
                        }
                        // Bracketed paste mode
                        2004 => {
                            self.buffer.set_bracketed_paste(enable);
                        }
                        _ => {}
                    }
                }
            }
            return;
        }

        // DECSCUSR: CSI Ps SP q -- Set Cursor Style
        if action == 'q' && intermediates == [b' '] {
            use crate::buffer::CursorShape;
            let shape = match p1 {
                0 => CursorShape::Default,
                1 => CursorShape::BlinkingBlock,
                2 => CursorShape::SteadyBlock,
                3 => CursorShape::BlinkingUnderline,
                4 => CursorShape::SteadyUnderline,
                5 => CursorShape::BlinkingBar,
                6 => CursorShape::SteadyBar,
                _ => CursorShape::Default,
            };
            self.buffer.set_cursor_shape(shape);
            return;
        }

        match action {
            'A' => self.buffer.move_up((p1.max(1)) as usize),
            'B' => self.buffer.move_down((p1.max(1)) as usize),
            'C' => self.buffer.move_right((p1.max(1)) as usize),
            'D' => self.buffer.move_left((p1.max(1)) as usize),
            'H' | 'f' => {
                let row = (p1.max(1) - 1) as usize;
                let col = (p2.max(1) - 1) as usize;
                self.buffer.cup_with_origin(col, row);
            }
            '@' => self.buffer.insert_chars((p1.max(1)) as usize),
            'P' => self.buffer.delete_chars((p1.max(1)) as usize),
            'X' => self.buffer.erase_chars((p1.max(1)) as usize),
            'J' => self.buffer.erase_display(p1),
            'K' => self.buffer.erase_line(p1),
            'L' => self.buffer.insert_lines((p1.max(1)) as usize),
            'M' => self.buffer.delete_lines((p1.max(1)) as usize),
            'S' => self.buffer.scroll_region_up((p1.max(1)) as usize),
            'T' => self.buffer.scroll_down((p1.max(1)) as usize),
            'r' => {
                let top = if p1 == 0 { 1 } else { p1 };
                let bottom = p2;
                self.buffer.set_scroll_region_1_based(top, bottom);
            }
            'g' => self.buffer.clear_tab_stop(p1),  // TBC: clear tab stop(s)
            's' => self.buffer.save_cursor(),
            'u' => self.buffer.restore_cursor(),
            'G' => self.buffer.set_column_1_based(p1),
            'd' => self.buffer.set_row_1_based(p1),
            'm' => {
                // SGR - Select Graphic Rendition
                // Handle 256-color (38;5;N) and truecolor (38;2;R;G;B) sequences
                let param_list: Vec<u16> = params.iter().flat_map(|p| p.iter().copied()).collect();

                if param_list.is_empty() {
                    apply_sgr(self.buffer, 0);
                    return;
                }

                let mut i = 0;
                while i < param_list.len() {
                    let code = param_list[i];
                    match code {
                        38 | 48 => {
                            // Extended color: need to parse subparams
                            let is_fg = code == 38;
                            let consumed =
                                apply_extended_sgr_from_slice(self.buffer, &param_list[i..], is_fg);
                            i += consumed;
                        }
                        _ => {
                            apply_sgr(self.buffer, code);
                            i += 1;
                        }
                    }
                }
            }
            _ => {}
        }
    }

    fn esc_dispatch(&mut self, _intermediates: &[u8], _ignore: bool, byte: u8) {
        match byte {
            b'D' => self.buffer.linefeed(),                  // IND
            b'M' => self.buffer.reverse_index(),             // RI
            b'c' => self.buffer.reset_to_initial_state(),    // RIS (full reset)
            b'H' => self.buffer.set_tab_stop(),              // HTS (set tab stop at cursor)
            b'=' => self.buffer.set_keypad_application_mode(true),  // DECKPAM
            b'>' => self.buffer.set_keypad_application_mode(false), // DECKPNM
            _ => {}
        }
    }
    fn hook(&mut self, _params: &Params, _intermediates: &[u8], _ignore: bool, _action: char) {}
    fn put(&mut self, _byte: u8) {}
    fn unhook(&mut self) {}
    fn osc_dispatch(&mut self, params: &[&[u8]], _bell_terminated: bool) {
        // OSC sequences: \e]Ps;Pt\a or \e]Ps;Pt\e\\
        // Ps = 0: Set icon name and window title
        // Ps = 1: Set icon name
        // Ps = 2: Set window title
        // Ps = 52: Clipboard manipulation (optional)
        if params.is_empty() {
            return;
        }

        let ps = std::str::from_utf8(params[0])
            .ok()
            .and_then(|s| s.parse::<u8>().ok())
            .unwrap_or(0);

        match ps {
            0 | 1 | 2 => {
                // Window/icon title -- store in buffer for the app to pick up
                if params.len() > 1 {
                    if let Ok(title) = std::str::from_utf8(params[1]) {
                        log::debug!("OSC title: {}", title);
                        self.buffer.title = Some(title.to_string());
                    }
                }
            }
            52 => {
                // Clipboard manipulation (read/write)
                // Format: \e]52;c;BASE64_DATA\a
                // For security, we only log this; actual clipboard access should be opt-in
                log::debug!("OSC 52 clipboard request (not implemented)");
            }
            _ => {}
        }
    }
}
