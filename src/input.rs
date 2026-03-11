//! Terminal input handling: key events -> PTY bytes
//!
//! Handles:
//! - Character input (UTF-8)
//! - Control keys (Ctrl+C, Ctrl+D, etc.)
//! - Arrow keys and function keys (CSI sequences)
//! - Paste handling (bracketed paste mode)

/// Keyboard modifier flags (GUI-independent replacement for gpui::Modifiers).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Modifiers {
    pub control: bool,
    pub alt: bool,
    pub shift: bool,
    /// Platform/Command key (macOS Cmd, Windows Win, etc.)
    pub platform: bool,
}

/// A keystroke event (GUI-independent replacement for gpui::Keystroke).
///
/// `key` is the logical key name (lowercase): "a", "enter", "up", "f1", etc.
/// `key_char` is the actual character produced (e.g. "A" when Shift+a), if any.
#[derive(Clone, Debug)]
pub struct Keystroke {
    pub key: String,
    pub key_char: Option<String>,
    pub modifiers: Modifiers,
}

/// Terminal input state for tracking modifier keys
#[derive(Clone, Debug, Default)]
pub struct InputState {
    /// Control key state
    pub ctrl: bool,
    /// Alt/Meta key state
    pub alt: bool,
    /// Shift key state
    pub shift: bool,
    /// Command/Super key state (macOS)
    pub cmd: bool,
    /// Cursor keys mode (application mode sends different sequences)
    pub application_cursor_keys: bool,
    /// Bracketed paste mode enabled
    pub bracketed_paste: bool,
    /// Focus event reporting enabled (DECSET 1004)
    pub focus_reporting: bool,
    /// Application keypad mode (DECKPAM / DECKPNM)
    pub keypad_application_mode: bool,
}

impl InputState {
    #[inline]
    pub fn clear(&mut self) {
        self.ctrl = false;
        self.alt = false;
        self.shift = false;
        self.cmd = false;
    }
}

/// Result of key processing - bytes to write to PTY
#[derive(Clone, Debug, PartialEq)]
pub enum KeyAction {
    /// Write these bytes to PTY
    Write(Vec<u8>),
    /// No action (unhandled key)
    None,
    /// Copy selected text to clipboard
    Copy(String),
    /// Paste from clipboard
    Paste,
}

impl KeyAction {
    /// Create a write action from a string
    #[inline]
    pub fn write(s: &str) -> Self {
        Self::Write(s.as_bytes().to_vec())
    }

    /// Create a write action from bytes
    #[inline]
    pub fn write_bytes(bytes: &[u8]) -> Self {
        Self::Write(bytes.to_vec())
    }

    /// Check if this action produces output
    #[inline]
    pub fn is_empty(&self) -> bool {
        matches!(self, KeyAction::None)
    }
}

/// Maps key events to terminal input bytes
pub struct TerminalInputMapper {
    state: InputState,
}

impl TerminalInputMapper {
    pub fn new() -> Self {
        Self {
            state: InputState::default(),
        }
    }

    /// Get current input state
    #[inline]
    pub fn state(&self) -> &InputState {
        &self.state
    }

    /// Clear modifier state
    #[inline]
    pub fn clear_modifiers(&mut self) {
        self.state.clear();
    }

    /// Process a keystroke and return action
    pub fn process_keystroke(&mut self, keystroke: &Keystroke) -> KeyAction {
        let mods = keystroke.modifiers;
        self.state.ctrl = mods.control;
        self.state.alt = mods.alt;
        self.state.shift = mods.shift;
        self.state.cmd = mods.platform;

        let key = keystroke.key.as_str();
        let key_char = keystroke.key_char.as_deref();

        // Handle Cmd+V for paste (macOS clipboard paste)
        if self.state.cmd {
            if key == "v" {
                return KeyAction::Paste;
            }
            // Cmd+C for copy
            if key == "c" {
                // Copy is handled at view level
                return KeyAction::None;
            }
        }

        // Handle paste via standard paste event (Cmd+V triggers paste action)
        // For now, we handle common paste shortcuts
        if key == "v" && self.state.ctrl {
            return KeyAction::Paste;
        }

        // Named keys with modifiers -> xterm modified key sequences
        // Must be checked before ctrl letter dispatch to avoid Ctrl+Arrow being eaten
        if let Some(action) = self.handle_modified_named_key(key) {
            return action;
        }

        // Control key combinations
        if self.state.ctrl {
            return self.handle_ctrl_combo(key);
        }

        // Alt key combinations (ESC prefix)
        if self.state.alt {
            return self.handle_alt_combo(key, key_char);
        }

        // Regular keys
        self.handle_regular_key(key, key_char)
    }

    /// Handle named keys (arrows, home, end, function keys, etc.) when any modifier is active.
    /// Returns None if the key is not a named key or no modifier is active.
    /// Uses xterm-style modifier encoding.
    /// Modifier values: Shift=2, Alt=3, Shift+Alt=4, Ctrl=5, Shift+Ctrl=6, Alt+Ctrl=7, Shift+Alt+Ctrl=8
    fn handle_modified_named_key(&self, key: &str) -> Option<KeyAction> {
        let modifier = self.xterm_modifier_param();
        if modifier <= 1 {
            return None; // No modifier active
        }

        // Keys that use \x1b[1;{mod}{suffix} format (arrows, home, end)
        match key {
            "up" | "down" | "right" | "left" | "home" | "end" => {
                let suffix = match key {
                    "up" => 'A',
                    "down" => 'B',
                    "right" => 'C',
                    "left" => 'D',
                    "home" => 'H',
                    "end" => 'F',
                    _ => unreachable!(),
                };
                let seq = format!("\x1b[1;{}{}", modifier, suffix);
                return Some(KeyAction::Write(seq.into_bytes()));
            }
            _ => {}
        }

        // Function keys F1-F4 use \x1b[1;{mod}P/Q/R/S format
        match key {
            "f1" => return Some(KeyAction::Write(format!("\x1b[1;{}P", modifier).into_bytes())),
            "f2" => return Some(KeyAction::Write(format!("\x1b[1;{}Q", modifier).into_bytes())),
            "f3" => return Some(KeyAction::Write(format!("\x1b[1;{}R", modifier).into_bytes())),
            "f4" => return Some(KeyAction::Write(format!("\x1b[1;{}S", modifier).into_bytes())),
            _ => {}
        }

        // Function keys F5-F12 and Insert/Delete/PageUp/PageDown use \x1b[{code};{mod}~ format
        let tilde_code = match key {
            "f5" => Some(15),
            "f6" => Some(17),
            "f7" => Some(18),
            "f8" => Some(19),
            "f9" => Some(20),
            "f10" => Some(21),
            "f11" => Some(23),
            "f12" => Some(24),
            "insert" => Some(2),
            "delete" => Some(3),
            "pageup" => Some(5),
            "pagedown" => Some(6),
            _ => None,
        };

        if let Some(code) = tilde_code {
            let seq = format!("\x1b[{};{}~", code, modifier);
            return Some(KeyAction::Write(seq.into_bytes()));
        }

        None
    }

    /// Compute the xterm modifier parameter from current InputState.
    /// Returns 1 (no modifier) through 8 (Shift+Alt+Ctrl).
    fn xterm_modifier_param(&self) -> u8 {
        let mut m: u8 = 1;
        if self.state.shift {
            m += 1;
        }
        if self.state.alt {
            m += 2;
        }
        if self.state.ctrl {
            m += 4;
        }
        m
    }

    /// Handle control key combinations
    fn handle_ctrl_combo(&self, key: &str) -> KeyAction {
        // Ctrl+@ (Ctrl+2) -> 0x00
        // Ctrl+[ (Ctrl+3) -> 0x1b (ESC)
        // Ctrl+\ (Ctrl+4) -> 0x1c
        // Ctrl+] (Ctrl+5) -> 0x1d
        // Ctrl+^ (Ctrl+6) -> 0x1e
        // Ctrl+/ (Ctrl+7 or Ctrl+_) -> 0x1f
        // Ctrl+8 -> DEL (0x7f) in some terminals

        // Common control characters
        match key {
            // Ctrl+Backspace -> 0x08 (BS)
            "backspace" => return KeyAction::write_bytes(&[0x08]),
            "a" | "A" => return KeyAction::write_bytes(&[0x01]),
            "b" | "B" => return KeyAction::write_bytes(&[0x02]),
            "c" | "C" => return KeyAction::write_bytes(&[0x03]), // SIGINT
            "d" | "D" => return KeyAction::write_bytes(&[0x04]), // EOT
            "e" | "E" => return KeyAction::write_bytes(&[0x05]),
            "f" | "F" => return KeyAction::write_bytes(&[0x06]),
            "g" | "G" => return KeyAction::write_bytes(&[0x07]), // Bell
            "h" | "H" => return KeyAction::write_bytes(&[0x08]), // BS
            "i" | "I" => return KeyAction::write_bytes(&[0x09]), // TAB
            "j" | "J" => return KeyAction::write_bytes(&[0x0a]), // LF
            "k" | "K" => return KeyAction::write_bytes(&[0x0b]),
            "l" | "L" => return KeyAction::write_bytes(&[0x0c]),
            "m" | "M" => return KeyAction::write_bytes(&[0x0d]), // CR
            "n" | "N" => return KeyAction::write_bytes(&[0x0e]),
            "o" | "O" => return KeyAction::write_bytes(&[0x0f]),
            "p" | "P" => return KeyAction::write_bytes(&[0x10]),
            "q" | "Q" => return KeyAction::write_bytes(&[0x11]),
            "r" | "R" => return KeyAction::write_bytes(&[0x12]),
            "s" | "S" => return KeyAction::write_bytes(&[0x13]),
            "t" | "T" => return KeyAction::write_bytes(&[0x14]),
            "u" | "U" => return KeyAction::write_bytes(&[0x15]),
            "v" | "V" => return KeyAction::write_bytes(&[0x16]),
            "w" | "W" => return KeyAction::write_bytes(&[0x17]),
            "x" | "X" => return KeyAction::write_bytes(&[0x18]),
            "y" | "Y" => return KeyAction::write_bytes(&[0x19]),
            "z" | "Z" => return KeyAction::write_bytes(&[0x1a]),
            "2" | "@" => return KeyAction::write_bytes(&[0x00]), // Ctrl+@
            "3" | "[" => return KeyAction::write_bytes(&[0x1b]), // ESC
            "4" | "\\" => return KeyAction::write_bytes(&[0x1c]),
            "5" | "]" => return KeyAction::write_bytes(&[0x1d]),
            "6" | "^" => return KeyAction::write_bytes(&[0x1e]),
            "7" | "/" | "_" => return KeyAction::write_bytes(&[0x1f]),
            "8" | "*" => return KeyAction::write_bytes(&[0x7f]), // DEL
            _ => {}
        }

        KeyAction::None
    }

    /// Handle Alt key combinations (ESC + character)
    fn handle_alt_combo(&self, key: &str, key_char: Option<&str>) -> KeyAction {
        // Alt key sends ESC prefix, then the typed character (prefer key_char so Shift works).
        if let Some(s) = key_char {
            let mut bytes = vec![0x1b];
            bytes.extend_from_slice(s.as_bytes());
            return KeyAction::Write(bytes);
        }

        if key.len() == 1 {
            let mut bytes = vec![0x1b]; // ESC
            bytes.push(key.as_bytes()[0]);
            return KeyAction::Write(bytes);
        }

        KeyAction::write_bytes(&[0x1b])
    }

    /// Handle regular (non-modifier) key presses
    fn handle_regular_key(&self, key: &str, key_char: Option<&str>) -> KeyAction {
        match key {
            "enter" => KeyAction::write_bytes(&[0x0d]),
            "backspace" => KeyAction::write_bytes(&[0x7f]),
            "tab" => {
                if self.state.shift {
                    // Shift+Tab (backtab)
                    KeyAction::write_bytes(b"\x1b[Z")
                } else {
                    KeyAction::write_bytes(&[0x09])
                }
            }
            "escape" => KeyAction::write_bytes(&[0x1b]),

            "up" => {
                if self.state.application_cursor_keys {
                    KeyAction::write_bytes(b"\x1bOA")
                } else {
                    KeyAction::write_bytes(b"\x1b[A")
                }
            }
            "down" => {
                if self.state.application_cursor_keys {
                    KeyAction::write_bytes(b"\x1bOB")
                } else {
                    KeyAction::write_bytes(b"\x1b[B")
                }
            }
            "right" => {
                if self.state.application_cursor_keys {
                    KeyAction::write_bytes(b"\x1bOC")
                } else {
                    KeyAction::write_bytes(b"\x1b[C")
                }
            }
            "left" => {
                if self.state.application_cursor_keys {
                    KeyAction::write_bytes(b"\x1bOD")
                } else {
                    KeyAction::write_bytes(b"\x1b[D")
                }
            }

            "home" => {
                if self.state.application_cursor_keys {
                    KeyAction::write_bytes(b"\x1bOH")
                } else {
                    KeyAction::write_bytes(b"\x1b[H")
                }
            }
            "end" => {
                if self.state.application_cursor_keys {
                    KeyAction::write_bytes(b"\x1bOF")
                } else {
                    KeyAction::write_bytes(b"\x1b[F")
                }
            }

            "pageup" => KeyAction::write_bytes(b"\x1b[5~"),
            "pagedown" => KeyAction::write_bytes(b"\x1b[6~"),
            "insert" => KeyAction::write_bytes(b"\x1b[2~"),
            "delete" => KeyAction::write_bytes(b"\x1b[3~"),

            "f1" => KeyAction::write_bytes(b"\x1bOP"),
            "f2" => KeyAction::write_bytes(b"\x1bOQ"),
            "f3" => KeyAction::write_bytes(b"\x1bOR"),
            "f4" => KeyAction::write_bytes(b"\x1bOS"),
            "f5" => KeyAction::write_bytes(b"\x1b[15~"),
            "f6" => KeyAction::write_bytes(b"\x1b[17~"),
            "f7" => KeyAction::write_bytes(b"\x1b[18~"),
            "f8" => KeyAction::write_bytes(b"\x1b[19~"),
            "f9" => KeyAction::write_bytes(b"\x1b[20~"),
            "f10" => KeyAction::write_bytes(b"\x1b[21~"),
            "f11" => KeyAction::write_bytes(b"\x1b[23~"),
            "f12" => KeyAction::write_bytes(b"\x1b[24~"),

            _ => {
                if let Some(s) = key_char {
                    KeyAction::write(s)
                } else {
                    KeyAction::None
                }
            }
        }
    }

    /// Generate paste start sequence for bracketed paste mode
    #[inline]
    pub fn paste_start(&self) -> &'static [u8] {
        b"\x1b[200~"
    }

    /// Generate paste end sequence for bracketed paste mode
    #[inline]
    pub fn paste_end(&self) -> &'static [u8] {
        b"\x1b[201~"
    }

    /// Set application cursor keys mode
    #[inline]
    pub fn set_application_cursor_keys(&mut self, enabled: bool) {
        self.state.application_cursor_keys = enabled;
    }

    /// Enable/disable bracketed paste mode
    #[inline]
    pub fn set_bracketed_paste(&mut self, enabled: bool) {
        self.state.bracketed_paste = enabled;
    }

    /// Enable/disable focus event reporting (DECSET 1004)
    #[inline]
    pub fn set_focus_reporting(&mut self, enabled: bool) {
        self.state.focus_reporting = enabled;
    }

    /// Enable/disable application keypad mode (DECKPAM / DECKPNM)
    #[inline]
    pub fn set_keypad_application_mode(&mut self, enabled: bool) {
        self.state.keypad_application_mode = enabled;
    }

    /// Generate focus-in sequence (\x1b[I) if focus reporting is enabled
    #[inline]
    pub fn focus_in(&self) -> Option<&'static [u8]> {
        if self.state.focus_reporting { Some(b"\x1b[I") } else { None }
    }

    /// Generate focus-out sequence (\x1b[O) if focus reporting is enabled
    #[inline]
    pub fn focus_out(&self) -> Option<&'static [u8]> {
        if self.state.focus_reporting { Some(b"\x1b[O") } else { None }
    }
}

impl Default for TerminalInputMapper {
    fn default() -> Self {
        Self::new()
    }
}

/// Convert clipboard text to paste payload
pub fn text_to_paste_bytes(text: &str) -> Vec<u8> {
    // Convert to bytes (UTF-8)
    text.as_bytes().to_vec()
}

// -- Mouse event encoding for PTY --

use crate::buffer::{MouseEncoding, MouseTrackingMode};

/// Mouse button identifiers for encoding
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MouseButton {
    Left,
    Middle,
    Right,
    Release,
    WheelUp,
    WheelDown,
}

/// Mouse modifier flags for encoding
#[derive(Clone, Copy, Debug, Default)]
pub struct MouseModifiers {
    pub shift: bool,
    pub alt: bool,
    pub ctrl: bool,
}

/// Encode a mouse event into bytes suitable for writing to PTY.
/// `col` and `row` are 0-based terminal cell coordinates.
/// Returns None if mouse tracking is disabled.
pub fn encode_mouse_event(
    button: MouseButton,
    col: usize,
    row: usize,
    tracking: MouseTrackingMode,
    encoding: MouseEncoding,
) -> Option<Vec<u8>> {
    encode_mouse_event_with_mods(button, col, row, tracking, encoding, MouseModifiers::default())
}

/// Encode a mouse event with modifier keys into bytes suitable for writing to PTY.
pub fn encode_mouse_event_with_mods(
    button: MouseButton,
    col: usize,
    row: usize,
    tracking: MouseTrackingMode,
    encoding: MouseEncoding,
    mods: MouseModifiers,
) -> Option<Vec<u8>> {
    if tracking == MouseTrackingMode::None {
        return None;
    }

    let mut cb = match button {
        MouseButton::Left => 0,
        MouseButton::Middle => 1,
        MouseButton::Right => 2,
        MouseButton::Release => 3,
        MouseButton::WheelUp => 64,
        MouseButton::WheelDown => 65,
    };

    // Add modifier flags: Shift=+4, Alt=+8, Ctrl=+16
    if mods.shift { cb += 4; }
    if mods.alt { cb += 8; }
    if mods.ctrl { cb += 16; }

    // X10 mode only reports button press (not release)
    if tracking == MouseTrackingMode::X10 && button == MouseButton::Release {
        return None;
    }

    match encoding {
        MouseEncoding::Sgr => {
            // SGR encoding: \x1b[<Cb;Cx;CyM  (press) or \x1b[<Cb;Cx;Cym (release)
            let final_char = if button == MouseButton::Release { 'm' } else { 'M' };
            Some(format!("\x1b[<{};{};{}{}", cb, col + 1, row + 1, final_char).into_bytes())
        }
        MouseEncoding::X10 | MouseEncoding::Utf8 => {
            // X10 encoding: \x1b[M CbCxCy (each byte = value + 32)
            // Limited to 223 columns/rows (255 - 32)
            let cx = (col as u8).saturating_add(33).min(255);
            let cy = (row as u8).saturating_add(33).min(255);
            let cb_byte = (cb as u8).saturating_add(32);
            Some(vec![0x1b, b'[', b'M', cb_byte, cx, cy])
        }
        MouseEncoding::Urxvt => {
            // URXVT encoding: \x1b[Cb;Cx;CyM
            Some(format!("\x1b[{};{};{}M", cb + 32, col + 1, row + 1).into_bytes())
        }
    }
}

/// Encode a mouse *motion* event into bytes suitable for writing to PTY.
/// Motion events set bit 5 (+32) on the button byte to indicate motion.
/// `col` and `row` are 0-based terminal cell coordinates.
pub fn encode_mouse_motion_event(
    button: MouseButton,
    col: usize,
    row: usize,
    tracking: MouseTrackingMode,
    encoding: MouseEncoding,
) -> Option<Vec<u8>> {
    if tracking == MouseTrackingMode::None {
        return None;
    }

    let base_cb = match button {
        MouseButton::Left => 0,
        MouseButton::Middle => 1,
        MouseButton::Right => 2,
        MouseButton::Release => 3,
        MouseButton::WheelUp => 64,
        MouseButton::WheelDown => 65,
    };

    // Bit 5 (+32) indicates motion
    let cb = base_cb + 32;

    match encoding {
        MouseEncoding::Sgr => {
            let final_char = if button == MouseButton::Release { 'm' } else { 'M' };
            Some(format!("\x1b[<{};{};{}{}", cb, col + 1, row + 1, final_char).into_bytes())
        }
        MouseEncoding::X10 | MouseEncoding::Utf8 => {
            let cx = (col as u8).saturating_add(33).min(255);
            let cy = (row as u8).saturating_add(33).min(255);
            let cb_byte = (cb as u8).saturating_add(32);
            Some(vec![0x1b, b'[', b'M', cb_byte, cx, cy])
        }
        MouseEncoding::Urxvt => {
            Some(format!("\x1b[{};{};{}M", cb + 32, col + 1, row + 1).into_bytes())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_sgr_mouse_press() {
        let bytes = encode_mouse_event(
            MouseButton::Left, 5, 10,
            MouseTrackingMode::Normal, MouseEncoding::Sgr,
        ).unwrap();
        assert_eq!(String::from_utf8(bytes).unwrap(), "\x1b[<0;6;11M");
    }

    #[test]
    fn test_sgr_mouse_release() {
        let bytes = encode_mouse_event(
            MouseButton::Release, 5, 10,
            MouseTrackingMode::Normal, MouseEncoding::Sgr,
        ).unwrap();
        assert_eq!(String::from_utf8(bytes).unwrap(), "\x1b[<3;6;11m");
    }

    #[test]
    fn test_x10_mouse_press() {
        let bytes = encode_mouse_event(
            MouseButton::Left, 0, 0,
            MouseTrackingMode::Normal, MouseEncoding::X10,
        ).unwrap();
        assert_eq!(bytes, vec![0x1b, b'[', b'M', 32, 33, 33]);
    }

    #[test]
    fn test_x10_no_release() {
        let result = encode_mouse_event(
            MouseButton::Release, 0, 0,
            MouseTrackingMode::X10, MouseEncoding::X10,
        );
        assert!(result.is_none());
    }

    #[test]
    fn test_tracking_disabled() {
        let result = encode_mouse_event(
            MouseButton::Left, 0, 0,
            MouseTrackingMode::None, MouseEncoding::Sgr,
        );
        assert!(result.is_none());
    }

    #[test]
    fn test_wheel_sgr() {
        let bytes = encode_mouse_event(
            MouseButton::WheelUp, 3, 7,
            MouseTrackingMode::Normal, MouseEncoding::Sgr,
        ).unwrap();
        assert_eq!(String::from_utf8(bytes).unwrap(), "\x1b[<64;4;8M");
    }

    // -- Tests for input fidelity improvements --

    #[test]
    fn test_shift_tab_backtab() {
        let mut mapper = TerminalInputMapper::new();
        let ks = Keystroke {
            key: "tab".into(),
            key_char: None,
            modifiers: Modifiers { shift: true, ..Default::default() },
        };
        let action = mapper.process_keystroke(&ks);
        assert_eq!(action, KeyAction::write_bytes(b"\x1b[Z"));
    }

    #[test]
    fn test_ctrl_backspace() {
        let mut mapper = TerminalInputMapper::new();
        let ks = Keystroke {
            key: "backspace".into(),
            key_char: None,
            modifiers: Modifiers { control: true, ..Default::default() },
        };
        let action = mapper.process_keystroke(&ks);
        assert_eq!(action, KeyAction::write_bytes(&[0x08]));
    }

    #[test]
    fn test_modified_f5_shift() {
        let mut mapper = TerminalInputMapper::new();
        let ks = Keystroke {
            key: "f5".into(),
            key_char: None,
            modifiers: Modifiers { shift: true, ..Default::default() },
        };
        let action = mapper.process_keystroke(&ks);
        // Shift=2, F5 code=15 -> \x1b[15;2~
        assert_eq!(action, KeyAction::Write("\x1b[15;2~".as_bytes().to_vec()));
    }

    #[test]
    fn test_modified_f1_ctrl() {
        let mut mapper = TerminalInputMapper::new();
        let ks = Keystroke {
            key: "f1".into(),
            key_char: None,
            modifiers: Modifiers { control: true, ..Default::default() },
        };
        let action = mapper.process_keystroke(&ks);
        // Ctrl=5, F1 -> \x1b[1;5P
        assert_eq!(action, KeyAction::Write("\x1b[1;5P".as_bytes().to_vec()));
    }

    #[test]
    fn test_modified_delete_alt() {
        let mut mapper = TerminalInputMapper::new();
        let ks = Keystroke {
            key: "delete".into(),
            key_char: None,
            modifiers: Modifiers { alt: true, ..Default::default() },
        };
        let action = mapper.process_keystroke(&ks);
        // Alt=3, Delete code=3 -> \x1b[3;3~
        assert_eq!(action, KeyAction::Write("\x1b[3;3~".as_bytes().to_vec()));
    }

    #[test]
    fn test_modified_pageup_ctrl_shift() {
        let mut mapper = TerminalInputMapper::new();
        let ks = Keystroke {
            key: "pageup".into(),
            key_char: None,
            modifiers: Modifiers { control: true, shift: true, ..Default::default() },
        };
        let action = mapper.process_keystroke(&ks);
        // Ctrl+Shift=6, PageUp code=5 -> \x1b[5;6~
        assert_eq!(action, KeyAction::Write("\x1b[5;6~".as_bytes().to_vec()));
    }

    #[test]
    fn test_mouse_shift_click_sgr() {
        let bytes = encode_mouse_event_with_mods(
            MouseButton::Left, 5, 10,
            MouseTrackingMode::Normal, MouseEncoding::Sgr,
            MouseModifiers { shift: true, ..Default::default() },
        ).unwrap();
        // Left=0 + Shift=4 -> cb=4
        assert_eq!(String::from_utf8(bytes).unwrap(), "\x1b[<4;6;11M");
    }

    #[test]
    fn test_mouse_ctrl_click_sgr() {
        let bytes = encode_mouse_event_with_mods(
            MouseButton::Left, 0, 0,
            MouseTrackingMode::Normal, MouseEncoding::Sgr,
            MouseModifiers { ctrl: true, ..Default::default() },
        ).unwrap();
        // Left=0 + Ctrl=16 -> cb=16
        assert_eq!(String::from_utf8(bytes).unwrap(), "\x1b[<16;1;1M");
    }

    #[test]
    fn test_focus_reporting() {
        let mut mapper = TerminalInputMapper::new();
        assert!(mapper.focus_in().is_none());
        assert!(mapper.focus_out().is_none());

        mapper.set_focus_reporting(true);
        assert_eq!(mapper.focus_in().unwrap(), b"\x1b[I");
        assert_eq!(mapper.focus_out().unwrap(), b"\x1b[O");
    }

    // -- Tests for mouse motion +32 flag --

    #[test]
    fn test_mouse_motion_sgr_adds_32() {
        let bytes = encode_mouse_motion_event(
            MouseButton::Left, 5, 10,
            MouseTrackingMode::ButtonEvent, MouseEncoding::Sgr,
        ).unwrap();
        // Left=0 + motion=32 -> cb=32
        assert_eq!(String::from_utf8(bytes).unwrap(), "\x1b[<32;6;11M");
    }

    #[test]
    fn test_mouse_motion_x10_encoding() {
        let bytes = encode_mouse_motion_event(
            MouseButton::Left, 0, 0,
            MouseTrackingMode::AnyEvent, MouseEncoding::X10,
        ).unwrap();
        // cb = 0 + 32 (motion) = 32, then X10 adds 32 to cb_byte -> 64
        assert_eq!(bytes, vec![0x1b, b'[', b'M', 64, 33, 33]);
    }

    #[test]
    fn test_mouse_motion_urxvt_encoding() {
        let bytes = encode_mouse_motion_event(
            MouseButton::Right, 3, 7,
            MouseTrackingMode::ButtonEvent, MouseEncoding::Urxvt,
        ).unwrap();
        // Right=2 + motion=32 -> cb=34, URXVT adds 32 -> 66
        assert_eq!(String::from_utf8(bytes).unwrap(), "\x1b[66;4;8M");
    }

    #[test]
    fn test_mouse_motion_disabled_tracking() {
        let result = encode_mouse_motion_event(
            MouseButton::Left, 0, 0,
            MouseTrackingMode::None, MouseEncoding::Sgr,
        );
        assert!(result.is_none());
    }

    // -- Tests for keypad application mode --

    #[test]
    fn test_keypad_application_mode_flag() {
        let mut mapper = TerminalInputMapper::new();
        assert!(!mapper.state().keypad_application_mode);

        mapper.set_keypad_application_mode(true);
        assert!(mapper.state().keypad_application_mode);

        mapper.set_keypad_application_mode(false);
        assert!(!mapper.state().keypad_application_mode);
    }
}
