//! Terminal cell types: Cell, CellStyle, and a GUI-independent Rgba color type.

/// A simple RGBA color type (GUI-independent replacement for gpui::Rgba).
///
/// Each component is a `f32` in `[0.0, 1.0]`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rgba {
    pub r: f32,
    pub g: f32,
    pub b: f32,
    pub a: f32,
}

impl Default for Rgba {
    fn default() -> Self {
        Self { r: 0.0, g: 0.0, b: 0.0, a: 1.0 }
    }
}

/// Construct an opaque Rgba from a 24-bit hex value (0x00RRGGBB).
pub fn rgb(hex: u32) -> Rgba {
    Rgba {
        r: ((hex >> 16) & 0xFF) as f32 / 255.0,
        g: ((hex >> 8) & 0xFF) as f32 / 255.0,
        b: (hex & 0xFF) as f32 / 255.0,
        a: 1.0,
    }
}

pub fn default_fg() -> Rgba {
    // Bright white for high contrast readability
    rgb(0xffffff)
}

pub fn default_bg() -> Rgba {
    // Darker background for better contrast
    rgb(0x0d0d12)
}

/// SGR (Select Graphic Rendition) attributes for terminal text styling
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CellStyle {
    pub bold: bool,
    pub dim: bool,
    pub italic: bool,
    pub underline: bool,
    pub blink: bool,
    pub strikethrough: bool,
    pub inverse: bool,
}

impl CellStyle {
    /// Create default style (no attributes)
    pub fn new() -> Self {
        Self::default()
    }

    /// Reset all style attributes to default
    pub fn reset(&mut self) {
        self.bold = false;
        self.dim = false;
        self.italic = false;
        self.underline = false;
        self.blink = false;
        self.strikethrough = false;
        self.inverse = false;
    }
}

/// Terminal cell containing character(s), colors, and styling information.
///
/// The `character` field holds the base character plus any combining marks
/// (e.g. `e` + `\u{0301}` for `e`). For most ASCII text this is a single char.
#[derive(Clone, Debug)]
pub struct Cell {
    pub character: String,
    pub fg: Rgba,
    pub bg: Rgba,
    /// SGR style attributes
    pub style: CellStyle,
    /// Marks the second half of a wide character (CJK, emoji, etc.)
    /// This cell is a placeholder and should not be rendered or interacted with directly.
    pub is_continuation: bool,
}

impl Default for Cell {
    fn default() -> Self {
        Self {
            character: String::from(" "),
            fg: default_fg(),
            bg: default_bg(),
            style: CellStyle::default(),
            is_continuation: false,
        }
    }
}

impl Cell {
    pub fn new(c: char) -> Self {
        Self {
            character: String::from(c),
            ..Default::default()
        }
    }

    /// Create a continuation placeholder cell for wide characters
    pub fn continuation(fg: Rgba, bg: Rgba, style: CellStyle) -> Self {
        Self {
            character: String::from('\0'),
            fg,
            bg,
            style,
            is_continuation: true,
        }
    }

    /// Append a combining mark to this cell's character string.
    pub fn append_combining(&mut self, c: char) {
        self.character.push(c);
    }

    /// Get the base (first) character, or space if empty.
    pub fn base_char(&self) -> char {
        self.character.chars().next().unwrap_or(' ')
    }

    /// Check if this cell is empty (only whitespace, not a continuation)
    pub fn is_empty(&self) -> bool {
        !self.is_continuation && self.character == " "
    }

    /// Get effective foreground color (considering inverse style)
    pub fn effective_fg(&self) -> Rgba {
        if self.style.inverse { self.bg } else { self.fg }
    }

    /// Get effective background color (considering inverse style)
    pub fn effective_bg(&self) -> Rgba {
        if self.style.inverse { self.fg } else { self.bg }
    }
}
