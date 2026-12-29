//! Sound and system notifications for new messages (ADR-008). Nothing from
//! the message, not even the sender's name, reaches another program.

use std::io::Write;
use std::path::Path;

/// The chosen notification sound; the terminal bell if no player is found.
pub fn sound(custom: Option<&Path>) {
    if !termchat_engine::notify::sound_custom(custom) {
        emit("\x07");
    }
}

/// A desktop notification through the terminal, always the same text.
pub fn system() {
    say("termchat: new message");
}

/// ADR-106: the warning, with nothing about the reason.
pub fn open_app() {
    say("Open termchat.app");
}

/// kitty speaks OSC 99; iTerm2, Ghostty, WezTerm and others OSC 9.
fn say(text: &str) {
    match std::env::var_os("KITTY_WINDOW_ID").is_some() {
        true => emit(&format!("\x1b]99;;{text}\x1b\\")),
        false => emit(&format!("\x1b]9;{text}\x07")),
    }
}

fn emit(s: &str) {
    let mut out = std::io::stdout();
    let _ = out.write_all(s.as_bytes());
    let _ = out.flush();
}
