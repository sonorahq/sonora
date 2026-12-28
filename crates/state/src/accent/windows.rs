use anyhow::Result;
use futures::StreamExt as _;
use futures::channel::mpsc;
use gpui::Hsla;
use windows::Foundation::TypedEventHandler;
use windows::UI::ViewManagement::{UIColorType, UISettings};

use super::colour;

/// Tells `tell` the accent colour of the Windows personalization settings, then again on every
/// change, until it answers `false`. Windows reports the change on a thread of its own, and only
/// while the `UISettings` it was asked on is alive.
pub async fn follow(mut tell: impl FnMut(Option<Hsla>) -> bool) -> Result<()> {
    let settings = UISettings::new()?;
    let (changed, mut changes) = mpsc::unbounded();
    settings.ColorValuesChanged(&TypedEventHandler::new(move |_, _| {
        changed.unbounded_send(()).ok();
        Ok(())
    }))?;
    loop {
        let accent = settings.GetColorValue(UIColorType::Accent)?;
        let channels = [accent.R, accent.G, accent.B].map(|channel| f64::from(channel) / 255.);
        if !tell(colour(channels)) || changes.next().await.is_none() {
            return Ok(());
        }
    }
}
