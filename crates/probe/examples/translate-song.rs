//! Translates a song with the `translate` crate the way the app does, and times it. Usage:
//! `translate-song [target locale] [lyrics.txt]`, into Spanish over a built-in Japanese song by
//! default.

use std::fs;
use std::sync::atomic::AtomicBool;
use std::time::Instant;

use anyhow::{Context as _, Result};
use translate::{Language, Translator};

const SAMPLE: &str = "\
君の名前を呼んだ
返事はもう聞こえない
夜明けまで走り続けて
涙はもう見せないよ

この街の灯りが消えても
あの日の約束は消えない
僕らはまだ夢の途中
君の手を離さないで

君の名前を呼んだ
返事はもう聞こえない
それでも僕は歌うよ
君に届くまで";

#[tokio::main(flavor = "multi_thread")]
async fn main() -> Result<()> {
    rustls::crypto::ring::default_provider()
        .install_default()
        .ok();

    let mut args = std::env::args().skip(1);
    let tag = args.next().unwrap_or_else(|| "es".to_owned());
    let sheet = match args.next() {
        Some(path) => fs::read_to_string(&path).with_context(|| format!("cannot read {path}"))?,
        None => SAMPLE.to_owned(),
    };
    let lines: Vec<&str> = sheet.lines().collect();
    let language = Language::from_tag(&tag).with_context(|| format!("no language for {tag}"))?;

    let started = Instant::now();
    let translated = Translator::new(reqwest::Client::new())
        .translate(&lines, language, &AtomicBool::new(true))
        .await?;
    let elapsed = started.elapsed();

    for (line, translation) in lines.iter().zip(&translated) {
        match line.trim().is_empty() {
            true => println!(),
            false => println!("  {line}\n    {translation}"),
        }
    }
    println!();
    println!("{} lines in {}ms", lines.len(), elapsed.as_millis());
    Ok(())
}
