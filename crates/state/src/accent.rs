#[cfg(any(target_os = "linux", target_os = "freebsd"))]
#[path = "accent/linux.rs"]
mod system;
#[cfg(target_os = "macos")]
#[path = "accent/macos.rs"]
mod system;
#[cfg(target_os = "windows")]
#[path = "accent/windows.rs"]
mod system;

use gpui::{Context, Hsla, Rgba};

use crate::AppSettings;

/// Keeps `settings` told of the system's accent colour for as long as the entity lives. A system
/// that offers none leaves it without one.
pub(crate) fn watch(cx: &mut Context<AppSettings>) {
    cx.spawn(async move |this, cx| {
        let tell = |accent| {
            this.update(cx, |settings, cx| settings.report_accent(accent, cx))
                .is_ok()
        };
        if let Err(error) = system::follow(tell).await {
            log::debug!("accent: cannot follow the system's accent colour: {error:#}");
        }
    })
    .detach();
}

/// The colour the sRGB channels name. A channel outside 0 to 1 is how the XDG settings portal
/// says that no accent is set.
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
