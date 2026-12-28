use anyhow::Result;
use ashpd::desktop::settings::Settings;
use futures::StreamExt as _;
use gpui::Hsla;

use super::colour;

/// Tells `tell` the accent colour of the XDG settings portal, then again on every change, until
/// it answers `false`. It subscribes before the first read, so a change between the two is not
/// missed.
pub async fn follow(mut tell: impl FnMut(Option<Hsla>) -> bool) -> Result<()> {
    let portal = Settings::new().await?;
    let mut changes = std::pin::pin!(portal.receive_accent_color_changed().await?);
    // a portal without the key answers with an error, yet may still gain one later
    let mut next = portal.accent_color().await.ok();
    loop {
        if let Some(color) = next
            && !tell(colour([color.red(), color.green(), color.blue()]))
        {
            return Ok(());
        }
        next = changes.next().await;
        if next.is_none() {
            return Ok(());
        }
    }
}
