#![cfg(windows)]
mod dialogs;
mod settings;
mod style;
pub fn complete_dialogs() {
    dialogs::complete();
}
pub fn set_theme(theme: hyprsill_core::ThemeTokens) {
    style::set(theme);
}
pub use settings::*;
