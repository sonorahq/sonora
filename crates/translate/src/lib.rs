//! Lyrics translation through Google Translate or the DeepL API.

mod language;
mod sheet;
mod translator;

pub use language::Language;
pub use sheet::{fill, texts, translations};
pub use translator::{Engine, Permission, Translator};
