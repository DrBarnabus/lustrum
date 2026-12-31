use std::path::Path;

use gpui_kit::{App, ClipboardItem};

/// What leaves the app for another program.
#[derive(Debug)]
pub enum Outgoing<'a> {
    /// Takes the place of what is on the clipboard.
    Copied(&'a str),
    Address(&'a str),
    /// A file or folder to be opened.
    Opened(&'a Path),
    /// A file to be shown in its folder.
    Shown(&'a Path),
}

pub type SendOut = fn(Outgoing<'_>, &App);

pub fn to_the_system(outgoing: Outgoing<'_>, cx: &App) {
    match outgoing {
        Outgoing::Copied(text) => cx.write_to_clipboard(ClipboardItem::new_string(text.to_owned())),
        Outgoing::Address(address) => cx.open_url(address),
        Outgoing::Opened(path) => cx.open_with_system(path),
        Outgoing::Shown(path) => cx.reveal_path(path),
    }
}
