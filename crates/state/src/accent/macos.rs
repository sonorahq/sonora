use std::ptr::NonNull;

use anyhow::Result;
use block2::RcBlock;
use futures::StreamExt as _;
use futures::channel::mpsc;
use gpui::Hsla;
use objc2_app_kit::{NSColor, NSColorSpace, NSSystemColorsDidChangeNotification};
use objc2_foundation::{NSNotification, NSNotificationCenter};

use super::colour;

/// Tells `tell` the accent colour of the macOS appearance settings, then again on every change,
/// until it answers `false`. With Multicolour chosen macOS answers with its blue.
pub async fn follow(mut tell: impl FnMut(Option<Hsla>) -> bool) -> Result<()> {
    let (changed, mut changes) = mpsc::unbounded();
    let block = RcBlock::new(move |_: NonNull<NSNotification>| {
        changed.unbounded_send(()).ok();
    });
    let center = NSNotificationCenter::defaultCenter();
    let observer = unsafe {
        center.addObserverForName_object_queue_usingBlock(
            Some(NSSystemColorsDidChangeNotification),
            None,
            None,
            &block,
        )
    };
    while tell(accent()) && changes.next().await.is_some() {}
    unsafe { center.removeObserver((*observer).as_ref()) };
    Ok(())
}

fn accent() -> Option<Hsla> {
    let accent =
        NSColor::controlAccentColor().colorUsingColorSpace(&NSColorSpace::sRGBColorSpace())?;
    colour([
        accent.redComponent(),
        accent.greenComponent(),
        accent.blueComponent(),
    ])
}
