//! Pure Rust VT100 terminal emulator -- zero GUI deps, usable in any Rust project.
//!
//! This crate provides a complete terminal emulation layer:
//! - **cell**: Cell and style types with a GUI-independent `Rgba` color type
//! - **buffer**: Terminal screen buffer with scrollback, alternate screen, mouse tracking
//! - **parser**: VT100/ANSI escape sequence parser (built on `vte`)
//! - **input**: Keyboard/mouse event to PTY byte encoding
//! - **pty**: PTY management (spawn shells, resize, read/write)

pub mod cell;
pub mod buffer;
pub mod parser;
pub mod input;
pub mod pty;

pub use cell::{Cell, CellStyle, Rgba, rgb, default_fg, default_bg};
pub use buffer::{TerminalBuffer, MouseTrackingMode, MouseEncoding, CursorShape};
pub use parser::TerminalParser;
pub use input::{
    InputState, KeyAction, Keystroke, Modifiers, MouseButton, MouseModifiers,
    TerminalInputMapper, text_to_paste_bytes,
    encode_mouse_event, encode_mouse_event_with_mods, encode_mouse_motion_event,
};
pub use pty::{PtyManager, PtyWriter};
