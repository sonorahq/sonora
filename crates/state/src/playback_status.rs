use crate::Origin;
use gpui::App;
use music::TrackId;

use crate::Playback;

/// What the player shows, on this app or on the device it steers, as far as a play button or the
/// card of a song can tell. A screen keeps the last one and draws again once it changed, so what
/// its cards show about playback has to be answered from here.
#[derive(Clone, Debug, PartialEq)]
pub struct PlaybackStatus {
    /// The song in the player.
    pub track: Option<TrackId>,
    /// What a play button for that song shows, read like [`Playback::control`].
    pub control: Option<bool>,
    /// The collection the song was queued from.
    pub origin: Option<Origin>,
    /// The collection a press is waiting for the tracks of.
    pub awaited: Option<Origin>,
}

impl PlaybackStatus {
    pub fn of(playback: &Playback, cx: &App) -> Self {
        Self {
            track: playback.shown_id(cx),
            control: playback.shown_control(cx),
            origin: playback.shown_origin(cx),
            awaited: playback.awaited().cloned(),
        }
    }

    /// Takes over what `playback` shows now and answers whether that is something else.
    pub fn follow(&mut self, playback: &Playback, cx: &App) -> bool {
        let now = Self::of(playback, cx);
        let changed = *self != now;
        *self = now;
        changed
    }

    /// Whether the player holds the song `id`, playing or paused.
    pub fn holds(&self, id: &TrackId) -> bool {
        self.track.as_ref() == Some(id)
    }

    /// Whether a play button for the song `id` shows pause.
    pub fn plays(&self, id: &TrackId) -> bool {
        self.holds(id) && self.control == Some(true)
    }

    /// What a play button for `origin` shows, read like [`Playback::control`]. `None` when the song
    /// came from somewhere else, so pressing it starts `origin` afresh.
    pub fn playing_from(&self, origin: &Origin) -> Option<bool> {
        self.control.filter(|_| {
            self.origin
                .as_ref()
                .is_some_and(|shown| shown.controls(origin))
        })
    }

    /// Whether a play button for `origin` shows pause: a press on it is still fetching its
    /// tracks, or its tracks play and no press on another collection is pending. Both answer
    /// the press in the frame it lands, before anything new plays.
    pub fn engaged(&self, origin: &Origin) -> bool {
        match &self.awaited {
            Some(awaited) => awaited == origin,
            None => self.playing_from(origin) == Some(true),
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::Origin;
    use music::ItemId;

    use super::PlaybackStatus;

    fn album(id: &str) -> Origin {
        Origin::album(ItemId::provider(id))
    }

    fn playing(origin: Origin) -> PlaybackStatus {
        PlaybackStatus {
            track: None,
            control: Some(true),
            origin: Some(origin),
            awaited: None,
        }
    }

    #[test]
    fn remote_saved_controls_toggle_both_library_buttons_without_restarting() {
        use crate::PinOrigin as _;
        use music::connect::Collection;

        let pin = ui::Pin::liked().plays().unwrap();
        let songs = Origin::saved();
        let mut status = playing(Origin::remote(&Collection::Saved));
        for active in [true, false] {
            status.control = Some(active);
            for button in [&pin, &songs] {
                assert_eq!(status.playing_from(button), Some(active));
                assert_eq!(status.engaged(button), active);
            }
            assert_eq!(status.playing_from(&album("one")), None);
        }
        assert_eq!(playing(songs.clone()).playing_from(&pin), None);
        assert_eq!(playing(pin).playing_from(&songs), None);
    }

    #[test]
    fn taking_back_saved_playback_preserves_both_controls() {
        use crate::PinOrigin as _;
        use logic::queue::Order;

        let pin = ui::Pin::liked().plays().unwrap();
        let mut queue = Order::new(false);
        let track = music::Track {
            id: Some(music::TrackId::Provider("song".into())),
            playable: true,
            ..music::Track::default()
        };
        let received = Origin::handed_over(logic::origin::Origin::saved());
        queue.start(vec![track], 0, Some(received));
        let mut status = playing(queue.origin().unwrap().clone());
        for active in [true, false] {
            status.control = Some(active);
            for button in [&pin, &Origin::saved()] {
                assert_eq!(status.playing_from(button), Some(active));
                assert_eq!(status.engaged(button), active);
            }
        }
        let mut restored = Order::<Origin>::new(false);
        let saved = serde_json::to_vec(&queue.record("fixture").unwrap()).unwrap();
        restored.revive(serde_json::from_slice(&saved).unwrap());
        assert!(restored.origin().unwrap().controls(&pin));
        assert!(!Origin::saved().controls(&pin));
    }

    #[test]
    fn a_pending_press_wins_over_what_plays() {
        let mut status = playing(album("one"));
        assert!(status.engaged(&album("one")));

        status.awaited = Some(album("two"));
        assert!(!status.engaged(&album("one")));
        assert!(status.engaged(&album("two")));

        // the press found no tracks, so the button of what still plays shows pause again
        status.awaited = None;
        assert!(status.engaged(&album("one")));
        assert!(!status.engaged(&album("two")));
    }
}
