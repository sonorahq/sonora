//! Standalone lyrics sources and Genius annotations. The sheet providers implement
//! `music::LyricsProvider` and read their sheets through the `lyrics` crate. Only
//! `sonora` names them, so an edit here rebuilds this crate and the binary alone.

pub mod genius;
pub mod kugou;
pub mod lrclib;
pub mod lrcred;
pub mod netease;
pub mod unison;
