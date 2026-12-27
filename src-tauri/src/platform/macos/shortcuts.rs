//! The shortcuts to start with.

// The first ones are the defaults. The first start uses the first of each that no other app has
// taken (`choose_free`). macOS has its own screenshots on Command+Shift+3, 4 and 5; these are the
// same numbers with Control in place of Command.
pub const CAPTURE_DEFAULTS: &[&str] = &["Ctrl+Shift+Digit4", "Alt+Shift+Digit4", "Ctrl+Shift+F9"];
pub const SCREEN_DEFAULTS: &[&str] = &["Ctrl+Shift+Digit3", "Alt+Shift+Digit3", "Ctrl+Shift+F10"];
pub const REPEAT_DEFAULTS: &[&str] = &["Ctrl+Shift+Digit2", "Alt+Shift+Digit2", "Ctrl+Shift+F11"];
pub const RECORD_DEFAULTS: &[&str] = &["Ctrl+Shift+Digit5", "Alt+Shift+Digit5", "Ctrl+Shift+F12"];

/// Keyboards for a Mac have no such key.
pub fn print_screen_is_taken() -> bool {
    false
}
