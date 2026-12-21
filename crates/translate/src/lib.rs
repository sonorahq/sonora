//! Lyrics translation through Google Translate. The whole song goes in one request, so each line
//! is read next to the lines around it, and the answer comes back one line per line.

mod language;
mod sheet;
mod translator;

pub use language::Language;
pub use sheet::{fill, texts, translations};
pub use translator::{Permission, Translator};
