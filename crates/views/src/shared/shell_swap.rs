//! What the player bar and the fullscreen player share while the player moves between the
//! shells, so the cover flies from one to the other and their buttons hand over.

use gpui::Global;

/// The name the playing cover is seen under, so the fullscreen player's cover flies in from the
/// player bar's.
pub(crate) const COVER_FLIGHT: &str = "playing-cover";

/// Whether the playing cover is in the air between the player bar and the fullscreen player,
/// so the player bar leaves its own undrawn until the flight lands. A narrow player with a panel
/// open keeps the bar's cover in place and sends nothing flying.
pub(crate) struct CoverAway(pub(crate) bool);

impl Global for CoverAway {}

/// How much of the opening fullscreen player shows yet, from 0 to 1, which its cover fades in
/// by while it flies above the fade the rest of the player is under.
pub(crate) struct CoverFade(pub(crate) f32);

impl Global for CoverFade {}

/// How much of its backdrop blurs the opening fullscreen player shows yet, from 0 to 1. The
/// zoom it opens with is a layer that drops every backdrop inside it, so once that lets go they
/// rise over the rest of the zoom rather than snapping on in one frame.
pub(crate) struct Backdrops(pub(crate) f32);

impl Global for Backdrops {}

/// How much room the player bar's cover takes beside the title, from 1 where it shows to 0 where
/// the title has slid over its place. Below `Room::Wide` the fullscreen player's artwork tab
/// tucks it away, since its big cover shows the same art, and the player bar under the player
/// tucks its own along while the player opens and closes, so the two never part.
pub(crate) struct CoverRoom(pub(crate) f32);

impl Global for CoverRoom {}

/// Which way the fullscreen player is moving between the shells, if it is. The player bar's
/// fullscreen button and the player's leave button share one spot, so while the player moves
/// the button of the shell it moves to paints above the fade and the other paints nothing.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum ShellSwap {
    #[default]
    Settled,
    Opening,
    Closing,
}

impl Global for ShellSwap {}
