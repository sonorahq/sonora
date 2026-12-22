use ashpd::desktop::settings::Settings;
use futures::StreamExt as _;
use gpui::{AsyncApp, Context, Hsla, Rgba, WeakEntity};

use crate::AppSettings;

/// Keeps `settings` told of the desktop's accent colour from the XDG settings portal, for as
/// long as the entity lives. A desktop whose portal offers none leaves it without one.
pub(crate) fn watch(cx: &mut Context<AppSettings>) {
    cx.spawn(async move |this, cx| {
        if let Err(error) = follow(&this, cx).await {
            log::debug!("accent: cannot follow the desktop's accent colour: {error}");
        }
    })
    .detach();
}

/// Reads the accent colour once and then again on every change. It subscribes first, so a change
/// between the two is not missed.
async fn follow(settings: &WeakEntity<AppSettings>, cx: &mut AsyncApp) -> ashpd::Result<()> {
    let portal = Settings::new().await?;
    let mut changes = std::pin::pin!(portal.receive_accent_color_changed().await?);
    // a portal without the key answers with an error, yet may still gain one later
    let mut next = portal.accent_color().await.ok();
    loop {
        if let Some(color) = next {
            let accent = colour([color.red(), color.green(), color.blue()]);
            let told = settings.update(cx, |settings, cx| settings.set_desktop_accent(accent, cx));
            if told.is_err() {
                return Ok(());
            }
        }
        next = changes.next().await;
        if next.is_none() {
            return Ok(());
        }
    }
}

/// The colour the portal's sRGB channels name. A channel outside 0 to 1 is how the portal says
/// that no accent is set.
fn colour(channels: [f64; 3]) -> Option<Hsla> {
    let set = channels.iter().all(|channel| (0. ..=1.).contains(channel));
    let [r, g, b] = channels.map(|channel| channel as f32);
    set.then(|| Rgba { r, g, b, a: 1. }.into())
}

#[cfg(test)]
mod tests {
    use super::colour;

    #[test]
    fn a_channel_out_of_range_means_no_accent() {
        assert!(colour([0.2, 0.5, 0.9]).is_some());
        assert_eq!(colour([-1., -1., -1.]), None);
        assert_eq!(colour([0.2, 0.5, 1.1]), None);
        assert_eq!(colour([f64::NAN, 0.5, 0.5]), None);
    }
}
