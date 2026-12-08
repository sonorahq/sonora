//! The cover flight and button handoff between the workspace and fullscreen player.

use gpui::prelude::*;
use gpui::{AnyElement, App, Global, deferred};

/// The shared flight name for the playing cover in both shells.
pub(crate) const COVER_FLIGHT: &str = "playing-cover";

/// The direction of a shell transition, or its resting phase.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum Phase {
    #[default]
    Settled,
    Opening,
    Closing,
}

/// The cover flight, fade and button handoff shared by both shells.
#[derive(Clone, Copy, PartialEq)]
pub(crate) struct ShellSwap {
    pub(crate) phase: Phase,
    /// Whether the bar leaves its cover undrawn while the cover flies between shells.
    pub(crate) away: bool,
    /// How much of the opening fullscreen cover shows, from 0 to 1.
    pub(crate) fade: f32,
    /// How much backdrop blur shows after the opening zoom lets go, from 0 to 1.
    pub(crate) backdrops: f32,
    /// How much room the bar's cover keeps beside its title, from 0 to 1.
    pub(crate) room: f32,
}

impl Global for ShellSwap {}

impl Default for ShellSwap {
    fn default() -> Self {
        Self {
            phase: Phase::Settled,
            away: false,
            fade: 1.,
            backdrops: 1.,
            room: 1.,
        }
    }
}

impl ShellSwap {
    /// Reads the transition, or its settled levels before the root first publishes it.
    pub(crate) fn global(cx: &App) -> Self {
        cx.try_global::<Self>().copied().unwrap_or_default()
    }

    /// Paints the arriving shell's button above the transition and hides the departing one's.
    pub(crate) fn handoff(self, button: impl IntoElement + Styled, arriving: Phase) -> AnyElement {
        match self.phase {
            Phase::Settled => button.into_any_element(),
            phase if phase == arriving => deferred(button).into_any_element(),
            _ => button.invisible().into_any_element(),
        }
    }
}
