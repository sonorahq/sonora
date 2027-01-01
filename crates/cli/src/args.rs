use std::ffi::OsString;
use std::io::{self, Write as _};
use std::path::{self, Path};
use std::process::ExitCode;

use clap::error::ErrorKind;
use clap::{
    Arg, ArgAction, Command, CommandFactory as _, FromArgMatches as _, Parser, Subcommand,
    ValueEnum, ValueHint,
};
use clap_complete::Shell;

use crate::commands::{
    CommandType, Format, Item, Kind, Level, Local, OutputChoice, OutputCommand, PlaybackCommand,
    PlaylistCommand, ProviderCommand, QueueCommand, Repeat, Request, SearchQuery, SessionCommand,
    Switch, Time, Watch,
};
use crate::item;

/// What `sonora output` takes to follow the system's default device.
const SYSTEM_OUTPUT: &str = "default";

/// The command line as the user types it. It is flat where `Request` is grouped, so the two
/// shapes are kept apart and joined in `into_command`.
#[derive(Parser)]
#[command(
    name = "sonora",
    about = "A native, familiar music streaming client",
    override_usage = "sonora [FILE_OR_LINK]...\n       sonora [--json] <COMMAND>",
    disable_help_subcommand = true,
    disable_version_flag = true,
    arg = Arg::new("version")
        .short('v')
        .long("version")
        .action(ArgAction::Version)
        .help("Print the version"),
)]
struct Args {
    #[command(subcommand)]
    command: Option<Sub>,
    /// Files to play or links to open
    #[arg(value_name = "FILE_OR_LINK", value_hint = ValueHint::AnyPath)]
    items: Vec<String>,
    /// Print the answer as JSON, for a script.
    #[arg(long, global = true)]
    json: bool,
}

/// A command line clap refused, or the help or version it was asked for, still to be printed.
pub struct Refusal(clap::Error);

impl Refusal {
    /// Prints it, help to stdout and a mistake to stderr, and gives the code to exit with.
    pub fn exit(self) -> ExitCode {
        self.0.print().ok();
        ExitCode::from(self.0.exit_code() as u8)
    }
}

/// Edits of the play order, available under `sonora queue`.
#[derive(Subcommand)]
enum QueueEdit {
    /// Remove an upcoming row by the `uid` printed in `sonora queue --json`.
    Remove { uid: String },
    /// Move an upcoming row to a gap in the upcoming queue.
    Move { uid: String, gap: usize },
    /// Drop everything queued after the current track.
    Clear,
}

#[derive(Subcommand)]
enum Sub {
    /// Resume playback, or play files, links or the best hit of a search now.
    Play {
        /// Files, or links of the current provider, to play now; the queue carries on after.
        #[arg(value_hint = ValueHint::AnyPath, value_parser = queued)]
        items: Vec<Item>,
        #[command(flatten)]
        searched: Searched,
    },
    /// Pause playback.
    Pause,
    /// Pause playback, or resume it when paused.
    #[command(alias = "play-pause")]
    Toggle,
    /// Skip to the next track.
    Next,
    /// Go back to the previous track.
    #[command(alias = "previous")]
    Prev,
    /// Jump to a point of the current track: `50` percent, `1:30` in, or `+10`/`-10` seconds away.
    Seek {
        /// A percent from 0 to 100, a time as `1:30` or `1:02:03`, or a step such as `+10` or
        /// `-1:30`.
        #[arg(allow_hyphen_values = true, value_parser = point)]
        point: PlaybackCommand,
    },
    /// Print the current track as JSON.
    Current,
    /// Print the current track as JSON again every time it changes, one line each, until
    /// stopped.
    Watch {
        /// Also print a line every second while a track plays, for a clock.
        #[arg(long)]
        position: bool,
    },
    /// Print or edit the queue: what played, what plays and what follows.
    Queue {
        #[command(subcommand)]
        edit: Option<QueueEdit>,
    },
    /// Print the lyrics of the current track, without looking any up.
    Lyrics,
    /// Print the volume, or set it: `50`, `+5`, `-5`.
    Volume {
        /// A level from 0 to 100, or a step from the current one.
        #[arg(allow_negative_numbers = true, value_parser = level)]
        level: Option<Level>,
    },
    /// Print whether playback is muted, or switch it.
    Mute { switch: Option<SwitchArg> },
    /// Print shuffle, or switch it.
    Shuffle { switch: Option<SwitchArg> },
    /// Print the current track's favorite state, or change it.
    Like { switch: Option<SwitchArg> },
    /// List or change the listener's playlists.
    Playlist {
        #[command(subcommand)]
        action: PlaylistArg,
    },
    /// Print repeat, or set it.
    Repeat { repeat: Option<RepeatArg> },
    /// Queue files or links after the tracks queued by hand.
    Add {
        /// Files, or links of the current provider.
        #[arg(
            required_unless_present = "search",
            value_hint = ValueHint::AnyPath,
            value_parser = queued
        )]
        items: Vec<Item>,
        #[command(flatten)]
        searched: Searched,
        /// Queue at this 1-based position: 1 plays next, 2 leaves one track ahead. Suggested
        /// tracks do not count.
        #[arg(long, allow_hyphen_values = true, value_parser = position)]
        at: Option<usize>,
    },
    /// Queue files or links right after the current track.
    PlayNext {
        /// Files, or links of the current provider.
        #[arg(
            required_unless_present = "search",
            value_hint = ValueHint::AnyPath,
            value_parser = queued
        )]
        items: Vec<Item>,
        #[command(flatten)]
        searched: Searched,
    },
    /// Search the current provider. Each hit ends in the link `add` and `play-next` take.
    Search {
        /// Words to look for; quote them when they hold characters the shell reads, such as
        /// `'`, `?` or `&`.
        #[arg(required = true)]
        query: Vec<String>,
        /// Only hits of this kind.
        #[arg(long = "type", short = 't', value_name = "TYPE")]
        kind: Option<KindArg>,
        /// How many hits to print.
        #[arg(long, short = 'n', default_value_t = 10)]
        limit: u16,
    },
    /// List the providers, whether each has an account and which one is current.
    Providers,
    /// Print the current provider, or switch to one that has an account.
    Provider {
        /// A provider as `sonora providers` lists it, such as `spotify`.
        slug: Option<String>,
    },
    /// List the audio output devices and which one is chosen.
    Outputs,
    /// Print the audio output device chosen, or play on another one.
    Output {
        /// A device by the id or name `sonora outputs` lists, or `default` to follow the
        /// system.
        #[arg(value_parser = output)]
        device: Option<OutputChoice>,
    },
    /// Print the Sonora Session Sonora is in, or start, join or leave one.
    Session {
        #[command(subcommand)]
        action: Option<SessionSub>,
    },
    /// Print the completion script for a shell.
    Completions { shell: Shell },
}

/// Edits of the listener's playlists, available under `sonora playlist`.
#[derive(Subcommand)]
enum PlaylistArg {
    /// List the playlists in the library.
    List,
    /// List every track of a playlist.
    Tracks { id: String },
    /// Play a playlist now; the queue carries on after.
    Play { id: String },
    /// Create a playlist, optionally filled with track ids.
    Create {
        name: String,
        /// Track ids to put in the new playlist.
        #[arg(long, num_args = 1..)]
        tracks: Vec<String>,
        /// Create in the local library instead of on the current provider.
        #[arg(long)]
        local: bool,
    },
    /// Rename a playlist.
    Rename { id: String, name: String },
    /// Set whether a playlist is public.
    Public {
        id: String,
        #[arg(action = ArgAction::Set, value_parser = visibility)]
        public: bool,
    },
    /// Add track ids to a playlist.
    Add {
        id: String,
        #[arg(required = true)]
        tracks: Vec<String>,
    },
    /// Drop every copy of the track ids from a playlist.
    Remove {
        id: String,
        #[arg(required = true)]
        tracks: Vec<String>,
    },
    /// Delete a playlist.
    Delete { id: String },
}

/// What `sonora session` does with a Sonora Session.
#[derive(Subcommand)]
enum SessionSub {
    /// Start a session on the current provider and print its code.
    Start,
    /// Join the session a friend's six-digit code names, or open the dialog to type it in.
    Join { code: Option<String> },
    /// Leave the session, which ends it for everyone when Sonora hosts it.
    Leave,
}

/// A search to take the best hit of, in place of files or links.
#[derive(clap::Args)]
struct Searched {
    /// Take the best hit of a search instead. The words follow; quote them when they hold
    /// characters the shell reads, such as `'`, `?` or `&`.
    #[arg(
        short = 's',
        long = "search",
        value_name = "QUERY",
        num_args = 1..,
        conflicts_with = "items"
    )]
    search: Option<Vec<String>>,
    /// The kind of hit `--search` takes.
    #[arg(
        short = 't',
        long = "type",
        value_name = "TYPE",
        default_value = "song",
        requires = "search"
    )]
    kind: KindArg,
    /// Search the local library instead of the current provider.
    #[arg(short = 'l', long = "local", requires = "search")]
    local: bool,
}

impl Searched {
    /// The items to play or queue: the search when one was given, else the files and links.
    fn or(self, items: Vec<Item>) -> Vec<Item> {
        let Some(words) = self.search else {
            return items;
        };
        let (text, kind) = (words.join(" "), self.kind.into());
        vec![match self.local {
            true => Item::Local { text, kind },
            false => Item::Search { text, kind },
        }]
    }
}

#[derive(Clone, Copy, ValueEnum)]
enum SwitchArg {
    On,
    Off,
    Toggle,
}

#[derive(Clone, Copy, ValueEnum)]
enum KindArg {
    Song,
    Album,
    Artist,
    Playlist,
}

#[derive(Clone, Copy, ValueEnum)]
enum RepeatArg {
    Off,
    All,
    One,
}

/// Reads the command line, `args` including the program name, with `version` for `--version`.
/// A mistake in a subcommand is refused. Any other, such as a flag a launcher added that Sonora
/// does not know, leaves the flags out and keeps the rest as things to open, so Sonora still
/// starts.
pub fn parse(args: Vec<OsString>, version: &'static str) -> Result<CommandType, Refusal> {
    let mut command = Args::command().version(version);
    let parsed = command
        .try_get_matches_from_mut(&args)
        .and_then(|matches| Args::from_arg_matches(&matches));
    let parsed = match parsed {
        Ok(parsed) => parsed,
        Err(error)
            if matches!(
                error.kind(),
                ErrorKind::DisplayHelp | ErrorKind::DisplayVersion
            ) || names_subcommand(&command, &args) =>
        {
            return Err(Refusal(error));
        }
        Err(_) => Args {
            command: None,
            json: false,
            items: args
                .iter()
                .skip(1)
                .filter_map(|arg| arg.to_str())
                .filter(|arg| !arg.starts_with('-'))
                .map(str::to_owned)
                .collect(),
        },
    };
    into_command(parsed, &mut command).map_err(Refusal)
}

/// Writes the completion script for `shell` to stdout. It is built whole first, since clap
/// panics when stdout closes under it, as it does when piped into `head`.
pub fn completions(shell: Shell) {
    // the version only has to be there for `-v` to build, a script never shows it
    let mut command = Args::command().version(env!("CARGO_PKG_VERSION"));
    let mut script = Vec::new();
    clap_complete::generate(shell, &mut command, "sonora", &mut script);
    io::stdout().write_all(&script).ok();
}

/// `line` is the command the arguments were read against, for the usage a refusal prints.
fn into_command(args: Args, line: &mut Command) -> Result<CommandType, clap::Error> {
    let Some(command) = args.command else {
        if let Some(typo) = args.items.iter().find(|item| is_typo(item)) {
            return Err(line.error(
                ErrorKind::InvalidSubcommand,
                format!("unrecognized subcommand '{typo}'"),
            ));
        }
        let items = args.items.into_iter().map(item::anchored).collect();
        return Ok(CommandType::Launch(items));
    };
    let format = match args.json {
        true => Format::Json,
        false => Format::Text,
    };
    let play = Request::Playback;
    let request = match command {
        Sub::Play { items, searched } => match searched.or(items) {
            items if items.is_empty() => play(PlaybackCommand::Play),
            items => Request::Queue(QueueCommand::Play(items)),
        },
        Sub::Pause => play(PlaybackCommand::Pause),
        Sub::Toggle => play(PlaybackCommand::Toggle),
        Sub::Next => play(PlaybackCommand::Next),
        Sub::Prev => play(PlaybackCommand::Previous),
        Sub::Seek { point } => play(point),
        Sub::Current => play(PlaybackCommand::CurrentTrack),
        Sub::Queue { edit } => match edit {
            None => Request::Queue(QueueCommand::Snapshot),
            Some(QueueEdit::Remove { uid }) => Request::Queue(QueueCommand::Remove { uid }),
            Some(QueueEdit::Move { uid, gap }) => Request::Queue(QueueCommand::Move { uid, gap }),
            Some(QueueEdit::Clear) => Request::Queue(QueueCommand::ClearUpcoming),
        },
        Sub::Lyrics => Request::Lyrics,
        Sub::Watch { position } => Request::Watch(Watch { position }),
        Sub::Volume { level } => play(PlaybackCommand::Volume(level)),
        Sub::Mute { switch } => play(PlaybackCommand::Mute(switch.map(Switch::from))),
        Sub::Shuffle { switch } => play(PlaybackCommand::Shuffle(switch.map(Switch::from))),
        Sub::Like { switch } => Request::Like(switch.map(Switch::from)),
        Sub::Playlist { action } => Request::Playlists(match action {
            PlaylistArg::List => PlaylistCommand::List,
            PlaylistArg::Tracks { id } => PlaylistCommand::Tracks { id },
            PlaylistArg::Play { id } => PlaylistCommand::Play { id },
            PlaylistArg::Create {
                name,
                tracks,
                local,
            } => PlaylistCommand::Create {
                name,
                tracks,
                local,
            },
            PlaylistArg::Rename { id, name } => PlaylistCommand::Rename { id, name },
            PlaylistArg::Public { id, public } => PlaylistCommand::Visibility { id, public },
            PlaylistArg::Add { id, tracks } => PlaylistCommand::AddTracks { id, tracks },
            PlaylistArg::Remove { id, tracks } => PlaylistCommand::RemoveTracks { id, tracks },
            PlaylistArg::Delete { id } => PlaylistCommand::Delete { id },
        }),
        Sub::Repeat { repeat } => play(PlaybackCommand::Repeat(repeat.map(Repeat::from))),
        Sub::Add {
            items,
            searched,
            at,
        } => {
            let items = searched.or(items);
            match at {
                Some(position) => Request::Queue(QueueCommand::At { items, position }),
                None => Request::Queue(QueueCommand::Add(items)),
            }
        }
        Sub::PlayNext { items, searched } => {
            Request::Queue(QueueCommand::PlayNext(searched.or(items)))
        }
        Sub::Search { query, kind, limit } => Request::Search(SearchQuery {
            text: query.join(" "),
            kind: kind.map(Kind::from),
            limit,
        }),
        Sub::Providers => Request::Provider(ProviderCommand::List),
        Sub::Provider { slug } => Request::Provider(ProviderCommand::Current(slug)),
        Sub::Outputs => Request::Output(OutputCommand::List),
        Sub::Output { device } => Request::Output(match device {
            None => OutputCommand::Current,
            Some(choice) => OutputCommand::Choose(choice),
        }),
        Sub::Session { action } => Request::Session(match action {
            None => SessionCommand::Status,
            Some(SessionSub::Start) => SessionCommand::Start,
            Some(SessionSub::Join { code }) => SessionCommand::Join(code),
            Some(SessionSub::Leave) => SessionCommand::Leave,
        }),
        Sub::Completions { shell } => return Ok(CommandType::Local(Local::Completions(shell))),
    };
    Ok(CommandType::Remote(request, format))
}

impl From<SwitchArg> for Switch {
    fn from(switch: SwitchArg) -> Self {
        match switch {
            SwitchArg::On => Self::On,
            SwitchArg::Off => Self::Off,
            SwitchArg::Toggle => Self::Toggle,
        }
    }
}

impl From<KindArg> for Kind {
    fn from(kind: KindArg) -> Self {
        match kind {
            KindArg::Song => Self::Song,
            KindArg::Album => Self::Album,
            KindArg::Artist => Self::Artist,
            KindArg::Playlist => Self::Playlist,
        }
    }
}

impl From<RepeatArg> for Repeat {
    fn from(repeat: RepeatArg) -> Self {
        match repeat {
            RepeatArg::Off => Self::Off,
            RepeatArg::All => Self::All,
            RepeatArg::One => Self::One,
        }
    }
}

/// Whether the first word after the program names a subcommand, so a mistake past it is the
/// user's to see rather than a launcher's to ignore.
fn names_subcommand(command: &Command, args: &[OsString]) -> bool {
    args.iter()
        .skip(1)
        .filter_map(|arg| arg.to_str())
        .find(|arg| !arg.starts_with('-'))
        .is_some_and(|word| command.find_subcommand(word).is_some())
}

/// A volume as typed: a signed step from the current level, or a level to land on.
fn level(text: &str) -> Result<Level, String> {
    let signed = text.starts_with(['+', '-']);
    let value: i16 = text
        .parse()
        .map_err(|_| format!("'{text}' is not a number"))?;
    match signed {
        true => i8::try_from(value)
            .map(Level::By)
            .map_err(|_| format!("a step of {value} is too large")),
        false => u8::try_from(value)
            .ok()
            .filter(|value| *value <= 100)
            .map(Level::To)
            .ok_or_else(|| format!("{value} is not between 0 and 100")),
    }
}

/// A point to seek to as typed: a bare number is a percent, `1:30` or `1:02:03` a time, and a
/// signed number or time such as `+10` or `-1:30` a step from where the track plays.
fn point(text: &str) -> Result<PlaybackCommand, String> {
    let refused =
        || format!("'{text}' is not a percent, a time such as 1:30 or a step such as +10");
    let step = text.strip_prefix(['+', '-']);
    let body = step.unwrap_or(text);
    if body.is_empty() || !body.chars().all(|c| c.is_ascii_digit() || c == ':') {
        return Err(refused());
    }
    let timed = body.contains(':');
    let seconds = match timed {
        true => clock(body),
        false => body.parse().ok(),
    }
    .ok_or_else(refused)?;
    if step.is_some() {
        let seconds = i64::try_from(seconds).map_err(|_| refused())?;
        let step = match text.starts_with('-') {
            true => -seconds,
            false => seconds,
        };
        return Ok(PlaybackCommand::SeekTime(Time::By(step)));
    }
    match timed {
        true => Ok(PlaybackCommand::SeekTime(Time::To(seconds))),
        false => u8::try_from(seconds)
            .ok()
            .filter(|percent| *percent <= 100)
            .map(PlaybackCommand::Seek)
            .ok_or_else(|| format!("{seconds} is not between 0 and 100; write a time as 1:30")),
    }
}

/// Whole seconds from `1:30` or `1:02:03`, or `None` when the text is not such a time. Every
/// part past the first is two digits under 60.
fn clock(text: &str) -> Option<u64> {
    let mut parts = text.split(':');
    let mut seconds: u64 = parts.next()?.parse().ok()?;
    let mut count = 1;
    for part in parts {
        count += 1;
        let value: u64 = part
            .parse()
            .ok()
            .filter(|value| part.len() == 2 && *value < 60)?;
        seconds = seconds.checked_mul(60)?.checked_add(value)?;
    }
    (count <= 3).then_some(seconds)
}

/// An output device as typed: `default`, or the id or name of one.
fn output(text: &str) -> Result<OutputChoice, String> {
    Ok(match text {
        SYSTEM_OUTPUT => OutputChoice::System,
        device => OutputChoice::Device(device.to_owned()),
    })
}

/// Playlist visibility as `on` or `off`.
fn visibility(text: &str) -> Result<bool, String> {
    match text {
        "on" => Ok(true),
        "off" => Ok(false),
        _ => Err("visibility must be on or off".to_owned()),
    }
}

/// A 1-based position in the upcoming queue: 1 puts the item right after the playing track.
fn position(text: &str) -> Result<usize, String> {
    let value: usize = text
        .parse()
        .map_err(|_| "position must be a positive number".to_owned())?;
    (value > 0)
        .then_some(value)
        .ok_or_else(|| "position must be at least 1".to_owned())
}

/// An item to queue as typed: an address goes as it is, a path has to name a file or a folder here.
fn queued(text: &str) -> Result<Item, String> {
    if item::is_address(text) {
        return Ok(Item::Link(text.to_owned()));
    }
    let path = path::absolute(item::local_path(text)).map_err(|error| error.to_string())?;
    match path.exists() {
        true => Ok(Item::Path(path)),
        false => Err(format!("no file at '{}'", path.display())),
    }
}

/// Whether an item meant as a file or link reads as a mistyped command instead: a bare word
/// that names no file here and is no address.
fn is_typo(item: &str) -> bool {
    !item.contains(['/', '\\', ':', '.']) && !Path::new(item).exists()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parsed(args: &[&str]) -> CommandType {
        let args: Vec<OsString> = std::iter::once("sonora")
            .chain(args.iter().copied())
            .map(OsString::from)
            .collect();
        match parse(args, "0.0.0") {
            Ok(command) => command,
            Err(_) => panic!("arguments should parse"),
        }
    }

    #[cfg(unix)]
    #[test]
    fn mixed_case_file_uris_open_and_queue_local_paths() {
        let path = std::env::current_exe().unwrap();
        let text = path.to_str().unwrap();
        let encoded = text.replace('%', "%25").replace(' ', "%20");
        for uri in [
            format!("FiLe://{encoded}"),
            format!("file://LocalHost{encoded}"),
        ] {
            let CommandType::Launch(items) = parsed(&[&uri]) else {
                panic!("expected a launch");
            };
            assert_eq!(items, [text]);

            let CommandType::Remote(request, _) = parsed(&["play", &uri]) else {
                panic!("expected a remote request");
            };
            assert_eq!(
                request,
                Request::Queue(QueueCommand::Play(vec![Item::Path(path.clone())]))
            );
        }
    }

    #[test]
    fn bare_localhost_file_uris_are_not_queued_as_relative_paths() {
        for uri in ["file://localhost", "FiLe://LocalHost", "FILE://LOCALHOST"] {
            let args = ["sonora", "play", uri].map(OsString::from);
            assert!(parse(args.to_vec(), "0.0.0").is_err());
        }
    }

    #[test]
    fn queue_reads_as_a_snapshot_request() {
        let CommandType::Remote(request, format) = parsed(&["queue"]) else {
            panic!("`sonora queue` should ask the running Sonora");
        };
        assert_eq!(request, Request::Queue(QueueCommand::Snapshot));
        assert_eq!(format, Format::Text);
        assert!(!request.streams());
    }

    #[test]
    fn queue_json_keeps_the_snapshot_request() {
        let CommandType::Remote(request, format) = parsed(&["queue", "--json"]) else {
            panic!("`sonora queue --json` should ask the running Sonora");
        };
        assert_eq!(request, Request::Queue(QueueCommand::Snapshot));
        assert_eq!(format, Format::Json);
    }

    #[test]
    fn queue_edits_map_to_control_requests() {
        for (args, command) in [
            (
                &["queue", "remove", "row-3"][..],
                QueueCommand::Remove {
                    uid: "row-3".to_owned(),
                },
            ),
            (
                &["queue", "move", "row-3", "2"][..],
                QueueCommand::Move {
                    uid: "row-3".to_owned(),
                    gap: 2,
                },
            ),
            (&["queue", "clear"][..], QueueCommand::ClearUpcoming),
        ] {
            let CommandType::Remote(request, _) = parsed(args) else {
                panic!("a queue edit should ask the running Sonora");
            };
            assert_eq!(request, Request::Queue(command));
        }
    }

    #[test]
    fn lyrics_reads_as_a_read_only_request_in_both_formats() {
        for (args, expected) in [
            (&["lyrics"][..], Format::Text),
            (&["lyrics", "--json"], Format::Json),
        ] {
            let CommandType::Remote(request, format) = parsed(args) else {
                panic!("`sonora lyrics` should ask the running Sonora");
            };
            assert_eq!(request, Request::Lyrics);
            assert_eq!(format, expected);
            assert!(!request.streams());
        }
    }

    #[test]
    fn mute_reads_and_changes_playback_in_both_formats() {
        for (args, switch, format) in [
            (&["mute"][..], None, Format::Text),
            (&["mute", "on"][..], Some(Switch::On), Format::Text),
            (&["mute", "off"][..], Some(Switch::Off), Format::Text),
            (&["mute", "toggle"][..], Some(Switch::Toggle), Format::Text),
            (&["mute", "--json"][..], None, Format::Json),
        ] {
            let CommandType::Remote(actual, actual_format) = parsed(args) else {
                panic!("`sonora mute` should ask the running Sonora");
            };
            assert_eq!(actual, Request::Playback(PlaybackCommand::Mute(switch)));
            assert_eq!(actual_format, format);
        }
    }

    #[test]
    fn like_reads_and_changes_the_current_favorite() {
        for (args, request, format) in [
            (&["like"][..], Request::Like(None), Format::Text),
            (
                &["like", "on"][..],
                Request::Like(Some(Switch::On)),
                Format::Text,
            ),
            (
                &["like", "off"][..],
                Request::Like(Some(Switch::Off)),
                Format::Text,
            ),
            (
                &["like", "toggle"][..],
                Request::Like(Some(Switch::Toggle)),
                Format::Text,
            ),
            (&["like", "--json"][..], Request::Like(None), Format::Json),
        ] {
            let CommandType::Remote(actual, actual_format) = parsed(args) else {
                panic!("`sonora like` should ask the running Sonora");
            };
            assert_eq!(actual, request);
            assert_eq!(actual_format, format);
        }
    }

    #[test]
    fn mute_rejects_an_unknown_switch() {
        let args = ["sonora", "mute", "perhaps"].map(OsString::from);
        assert!(parse(args.to_vec(), "0.0.0").is_err());
    }

    #[test]
    fn like_rejects_an_unknown_switch() {
        let args = ["sonora", "like", "perhaps"].map(OsString::from);
        assert!(parse(args.to_vec(), "0.0.0").is_err());
    }

    #[test]
    fn add_places_a_search_at_a_chosen_position() {
        let CommandType::Remote(request, _) = parsed(&["add", "--at", "3", "-s", "daft", "punk"])
        else {
            panic!("a search should ask the running Sonora");
        };
        assert_eq!(
            request,
            Request::Queue(QueueCommand::At {
                items: vec![Item::Search {
                    text: "daft punk".to_owned(),
                    kind: Kind::Song,
                }],
                position: 3,
            })
        );
    }

    #[test]
    fn add_refuses_a_position_below_one() {
        for at in ["0", "-1", "not-a-number"] {
            let args = ["sonora", "add", "--at", at, "-s", "queen"].map(OsString::from);
            assert!(parse(args.to_vec(), "0.0.0").is_err(), "position: {at}");
        }
    }

    #[test]
    fn playlist_actions_map_to_control_requests() {
        for (args, command) in [
            (&["playlist", "list"][..], PlaylistCommand::List),
            (
                &["playlist", "tracks", "p1"][..],
                PlaylistCommand::Tracks {
                    id: "p1".to_owned(),
                },
            ),
            (
                &["playlist", "play", "p1"][..],
                PlaylistCommand::Play {
                    id: "p1".to_owned(),
                },
            ),
            (
                &["playlist", "create", "Road trip"][..],
                PlaylistCommand::Create {
                    name: "Road trip".to_owned(),
                    tracks: Vec::new(),
                    local: false,
                },
            ),
            (
                &[
                    "playlist", "create", "Local", "--local", "--tracks", "a", "b",
                ][..],
                PlaylistCommand::Create {
                    name: "Local".to_owned(),
                    tracks: vec!["a".to_owned(), "b".to_owned()],
                    local: true,
                },
            ),
            (
                &["playlist", "rename", "p1", "New name"][..],
                PlaylistCommand::Rename {
                    id: "p1".to_owned(),
                    name: "New name".to_owned(),
                },
            ),
            (
                &["playlist", "public", "p1", "on"][..],
                PlaylistCommand::Visibility {
                    id: "p1".to_owned(),
                    public: true,
                },
            ),
            (
                &["playlist", "add", "p1", "t1", "t2"][..],
                PlaylistCommand::AddTracks {
                    id: "p1".to_owned(),
                    tracks: vec!["t1".to_owned(), "t2".to_owned()],
                },
            ),
            (
                &["playlist", "remove", "p1", "t1"][..],
                PlaylistCommand::RemoveTracks {
                    id: "p1".to_owned(),
                    tracks: vec!["t1".to_owned()],
                },
            ),
            (
                &["playlist", "delete", "p1"][..],
                PlaylistCommand::Delete {
                    id: "p1".to_owned(),
                },
            ),
        ] {
            let CommandType::Remote(request, _) = parsed(args) else {
                panic!("a playlist action should ask the running Sonora");
            };
            assert_eq!(request, Request::Playlists(command));
        }
    }

    #[test]
    fn output_tells_the_system_default_from_a_device() {
        for (args, command) in [
            (&["outputs"][..], OutputCommand::List),
            (&["output"][..], OutputCommand::Current),
            (
                &["output", "default"][..],
                OutputCommand::Choose(OutputChoice::System),
            ),
            (
                &["output", "USB DAC"][..],
                OutputCommand::Choose(OutputChoice::Device("USB DAC".to_owned())),
            ),
        ] {
            let CommandType::Remote(request, _) = parsed(args) else {
                panic!("an output command should ask the running Sonora");
            };
            assert_eq!(request, Request::Output(command));
        }
    }

    #[test]
    fn playlist_public_refuses_other_words() {
        let args = ["sonora", "playlist", "public", "p1", "perhaps"].map(OsString::from);
        assert!(parse(args.to_vec(), "0.0.0").is_err());
    }

    #[test]
    fn local_search_plays_or_queues_a_local_match() {
        let local = |text: &str, kind| Item::Local {
            text: text.to_owned(),
            kind,
        };
        for (args, request) in [
            (
                &["play", "-s", "one", "more", "time", "--local"][..],
                QueueCommand::Play(vec![local("one more time", Kind::Song)]),
            ),
            (
                &["add", "-l", "-t", "album", "-s", "dark", "side"][..],
                QueueCommand::Add(vec![local("dark side", Kind::Album)]),
            ),
            (
                &["play-next", "--local", "-t", "playlist", "-s", "mix"][..],
                QueueCommand::PlayNext(vec![local("mix", Kind::Playlist)]),
            ),
            (
                &["play", "-t", "artist", "-s", "queen"][..],
                QueueCommand::Play(vec![Item::Search {
                    text: "queen".to_owned(),
                    kind: Kind::Artist,
                }]),
            ),
        ] {
            let CommandType::Remote(actual, _) = parsed(args) else {
                panic!("a search should ask the running Sonora");
            };
            assert_eq!(actual, Request::Queue(request));
        }
    }

    #[test]
    fn local_needs_a_search() {
        let args = ["sonora", "play", "--local"].map(OsString::from);
        assert!(parse(args.to_vec(), "0.0.0").is_err());
    }
}
