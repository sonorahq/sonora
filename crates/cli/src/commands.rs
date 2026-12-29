use std::path::PathBuf;

use clap_complete::Shell;
use serde::{Deserialize, Serialize};

/// Type of possible CLI commands: whether is can be executed right there or needs to be sent as request
pub enum CommandType {
    /// Plain `sonora` or `sonora <paths|links>`: claims the instance or hands the items over.
    Launch(Vec<String>),
    /// Answered by this process alone, whether or not Sonora runs.
    Local(Local),
    /// Sent to the running instance, which is started first if the request allows it. The
    /// answer is printed in `Format`.
    Remote(Request, Format),
}

/// How a command line prints what it is answered.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    /// For a person to read: words, and tables with a header.
    Text,
    /// For a script: the answer as JSON on one line. Stands for `--json`
    Json,
}

/// Local CLI commands that can be executed without `Sonora` running or requesting is's socket
pub enum Local {
    /// Prints the completion script for a shell. Stands for `sonora completions <shell>`
    Completions(Shell),
}

/// CLI commands that need to sent request to the running `Sonora` application
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Request {
    /// Commands serving playback manipulation
    Playback(PlaybackCommand),
    /// Commands serving queue manipulation
    Queue(QueueCommand),
    /// Commands serving provider manipulation
    Provider(ProviderCommand),
    /// A search on the current provider. Stands for `sonora search <query>`
    Search(SearchQuery),
    /// What plays, sent again every time it changes, until the command line hangs up. Stands
    /// for `sonora watch`
    Watch(Watch),
    /// Commands serving Sonora Session, listening together with other Sonora apps
    Session(SessionCommand),
    /// Commands serving the listener's playlists. Stands for `sonora playlist ...`
    Playlists(PlaylistCommand),
    /// Commands serving the audio output device
    Output(OutputCommand),
    /// The lyrics of the current track, as already held, without looking any up. Stands for
    /// `sonora lyrics`
    Lyrics,
    /// Reads or changes whether the current track is a favorite. Stands for `sonora like`
    Like(Option<Switch>),
    /// Lists the liked songs of the current music source or the local library.
    Likes { local: bool },
}

impl Request {
    /// Whether the answer is a stream of replies rather than one, so the command line waits
    /// for as long as it takes rather than giving up on a slow answer.
    pub fn streams(&self) -> bool {
        matches!(self, Self::Watch(_))
    }
}

/// Commands serving playlist management
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum PlaylistCommand {
    /// Lists the playlists in the library, once they have loaded. Stands for
    /// `sonora playlist list`
    List,
    /// Lists every track of a playlist. Stands for `sonora playlist tracks <id>`
    Tracks { id: String },
    /// Plays a playlist at once, as `QueueCommand::Play` plays a link to one. Stands for
    /// `sonora playlist play <id>`
    Play { id: String },
    /// Creates a playlist, optionally filled with track ids. Stands for
    /// `sonora playlist create <name>`
    Create {
        name: String,
        tracks: Vec<String>,
        local: bool,
    },
    /// Renames a playlist. Stands for `sonora playlist rename <id> <name>`
    Rename { id: String, name: String },
    /// Sets whether a playlist is public. Stands for `sonora playlist public <id> on|off`
    Visibility { id: String, public: bool },
    /// Adds track ids to a playlist. Stands for `sonora playlist add <id> <track>...`
    AddTracks { id: String, tracks: Vec<String> },
    /// Drops track ids from a playlist. Stands for `sonora playlist remove <id> <track>...`
    RemoveTracks { id: String, tracks: Vec<String> },
    /// Deletes a playlist. Stands for `sonora playlist delete <id>`
    Delete { id: String },
}

/// Commands serving the device Sonora plays its sound on
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum OutputCommand {
    /// Lists the output devices the system offers. Stands for `sonora outputs`
    List,
    /// Returns the device chosen to play on. Stands for `sonora output`
    Current,
    /// Moves playback onto a device and keeps it. Stands for `sonora output <device>`
    Choose(OutputChoice),
}

/// The output device to play on.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum OutputChoice {
    /// Whatever the system plays on, following it when it changes.
    System,
    /// A device by the id or the name `sonora outputs` lists it under.
    Device(String),
}

/// How `sonora watch` follows what plays.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Watch {
    /// Also a line every second while a track plays, for a clock. Stands for `--position`
    pub position: bool,
}

/// What to search for on the current provider, and how much of it to answer.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SearchQuery {
    pub text: String,
    /// Only hits of this kind, every kind when `None`.
    pub kind: Option<Kind>,
    pub limit: u16,
}

/// What a search hit is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Kind {
    Song,
    Album,
    Artist,
    Playlist,
}

/// Commands serving playback manipulation
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum PlaybackCommand {
    /// Triggers current playback's Play. Stands for `sonora play`
    Play,
    /// Pauses current playback. Stands for `sonora pause`
    Pause,
    /// Pauses what plays, or resumes what is paused. Stands for `sonora toggle`
    Toggle,
    /// Plays next song in the queue. Stands for `sonora next`
    Next,
    /// Plays previous song in the queue. Stands for `sonora prev`
    Previous,
    /// Puts current playback's slider on provided procentage (0% is start, 100% is end of the track). Stands for `sonora seek N`, where N is in [0, 100]
    Seek(u8),
    /// Moves the current track to a time or by a step from where it is, in whole seconds and
    /// held inside the track. Stands for `sonora seek 1:30`, `sonora seek +10` or `sonora seek -10`
    SeekTime(Time),
    /// Returns current track's information. Stands for `sonora current`
    CurrentTrack,
    /// Returns or sets volume in order to `Switch`. Stands for `sonora volume < +/-N|N >`
    Volume(Option<Level>),
    /// Returns or sets playback mute. Stands for `sonora mute [on|off|toggle]`
    Mute(Option<Switch>),
    /// Returns or sets playback shuffle in order to `Switch`. Stands for `sonora shuffle <on|off|toggle>`
    Shuffle(Option<Switch>),
    /// Returns or sets playback repeat in order to `Repeat`. Stands for `sonora repeat <off|all|one>`
    Repeat(Option<Repeat>),
}

/// Commands serving provider manipulation
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ProviderCommand {
    /// Lists every provider, whether it has an account and which one is current. Stands for
    /// `sonora providers`
    List,
    /// Returns the current provider's slug, or switches to the one named, which has to have an
    /// account. Stands for `sonora provider [slug]`
    Current(Option<String>),
}

/// Commands serving Sonora Session
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum SessionCommand {
    /// Returns the session Sonora is in, if any. Stands for `sonora session`
    Status,
    /// Starts a session on the current provider. Stands for `sonora session start`
    Start,
    /// Joins the session a six-digit code names, or opens the dialog that takes one when none is
    /// given. Stands for `sonora session join [code]`
    Join(Option<String>),
    /// Leaves the session, ending it when Sonora hosts it. Stands for `sonora session leave`
    Leave,
}

/// Commands serving queue manipulation
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum QueueCommand {
    /// Returns a read-only snapshot of the queue, without changing playback. Stands for
    /// `sonora queue`
    Snapshot,
    /// Queues items after the ones queued by hand. Stands for `sonora add <items>`
    Add(Vec<Item>),
    /// Queues items right after the current track. Stands for `sonora play-next <items>`
    PlayNext(Vec<Item>),
    /// Queues items at a 1-based position in the upcoming queue: 1 plays next. Stands for
    /// `sonora add --at N <items>`
    At { items: Vec<Item>, position: usize },
    /// Plays items at once, right after the current track so the rest of the queue follows
    /// them. Stands for `sonora play <items>`
    Play(Vec<Item>),
    /// Removes the upcoming queue row with this occurrence id. Stands for `sonora queue remove <uid>`
    Remove { uid: String },
    /// Moves an upcoming row to a gap in the upcoming queue. Stands for
    /// `sonora queue move <uid> <gap>`
    Move { uid: String, gap: usize },
    /// Drops everything queued after the current track. Stands for `sonora queue clear`
    ClearUpcoming,
}

/// Something to queue: a link of the current provider, or a file the running Sonora reads.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Item {
    Link(String),
    /// Always absolute, since the running Sonora sits in another folder.
    Path(PathBuf),
    /// The best hit of this kind for a search on the current provider, the one `sonora search`
    /// lists first. It is queued alone. Stands for `sonora add -s <query>`
    Search {
        text: String,
        kind: Kind,
    },
    /// The best match of this kind in the local library, ranked as the search page ranks it,
    /// with no provider asked. It is queued alone. Stands for `sonora add -s <query> --local`
    Local {
        text: String,
        kind: Kind,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Level {
    To(u8),
    By(i8),
}

/// A point in a track for `seek` to move to: whole seconds from its start, or a signed step
/// from where it plays now.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Time {
    To(u64),
    By(i64),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Switch {
    On,
    Off,
    Toggle,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Repeat {
    Off,
    All,
    One,
}
