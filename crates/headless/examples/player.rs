//! A host over `headless`, end to end: it builds a [`Session`] over the providers the host
//! chooses, signs the local provider in with a music folder, reads the library through the
//! session's API, builds a play order with `logic`, and drives the playback engine while
//! printing what it reports. It is the smallest real use of the crate — the same calls a
//! terminal UI or a daemon makes — and doubles as a smoke test that the engine still plays
//! files on this machine.
//!
//! ```sh
//! cargo run -p headless --example player -- ~/Music
//! ```
//!
//! While it plays, stdin takes `p` to pause or resume, `n` for the next track, `b` for the
//! previous one and `q` to quit. `--limit N` stops after N tracks end, `--shuffle` mixes the
//! queue, and `--data DIR` keeps the scan's state somewhere other than the usual data folder.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context as _, Result, bail};
use headless::logic::queue::Order;
use headless::music::{self, PlaybackEvent, SignIn, Track};
use headless::{Engine, Session, flat_config};

/// How often a `Position` event is worth a line; the engine reports every half second.
const POSITION_EVERY: Duration = Duration::from_secs(5);

const HELP: &str = "usage: player <music folder> [--data DIR] [--limit N] [--shuffle]";

struct Args {
    folder: PathBuf,
    data: Option<PathBuf>,
    limit: Option<usize>,
    shuffle: bool,
}

#[tokio::main]
async fn main() -> Result<()> {
    let args = parse_args()?;
    // The scan keys its cache by the path it is given, so two folders named alike under
    // different working directories would share entries. Resolve it once, up front.
    let folder = args
        .folder
        .canonicalize()
        .with_context(|| format!("cannot resolve {}", args.folder.display()))?;
    let mut session = Session::new(vec![local_provider(args.data.clone())]);

    for info in session.providers() {
        println!(
            "{} ({}) · kind {} · sign-in {:?} · stored {}",
            info.name, info.slug, info.kind, info.sign_in_options, info.stored,
        );
    }
    match session.restore_any().await? {
        Some(slug) => println!("restored the stored {slug} session"),
        None => println!("no stored session"),
    }

    // A real host answers prompts and input however it surfaces them; the local provider asks
    // for neither, so the sink only logs and the channel stays open but unfed.
    let prompt: music::PromptSink = Arc::new(|prompt| println!("sign-in: {prompt:?}"));
    let (_sender, input) = tokio::sync::mpsc::unbounded_channel::<String>();
    session
        .sign_in("local", SignIn::Path(vec![folder.clone()]), prompt, input)
        .await
        .context("cannot sign in the local provider")?;

    let account = session.account().context("sign-in left no account")?;
    println!(
        "signed in to {} ({:?})",
        account.profile.display_name,
        session.shape()
    );
    let api = session.api().context("no playback account")?;
    let playback = session.playback().context("no playback account")?;

    let tracks = api.all_tracks().await.context("cannot list the library")?;
    let playable = tracks
        .iter()
        .filter(|track| track.playable || track.id.is_some())
        .count();
    println!(
        "{} tracks in {}, {playable} playable",
        tracks.len(),
        folder.display()
    );
    if playable == 0 {
        bail!("{} holds no playable audio", folder.display());
    }

    let first = tracks
        .iter()
        .position(|track| track.playable || track.id.is_some())
        .context("the library has no playable track")?;
    let mut order = Order::<()>::new(args.shuffle);
    let current = order
        .start(tracks, first, None)
        .context("the queue refused the library")?;

    let engine = Engine::start(playback.as_ref(), flat_config(None));
    let (player, mut events) = engine.into_parts();

    announce(&current);
    cue(player.as_ref(), &current)?;

    // Tokio's stdin reads on a blocking thread that cannot be cancelled, so a pending read
    // would keep the runtime alive after the queue ends. A plain stdin thread dies with the
    // process instead; its lines arrive here through a channel.
    let (command_sender, mut lines) = tokio::sync::mpsc::unbounded_channel();
    std::thread::spawn(move || {
        let stdin = std::io::stdin();
        let mut line = String::new();
        loop {
            line.clear();
            match stdin.read_line(&mut line) {
                Ok(0) => break,
                Ok(_) if command_sender.send(line.trim_end().to_owned()).is_ok() => {}
                Ok(_) => break,
                Err(error) => {
                    eprintln!("cannot read stdin: {error}");
                    break;
                }
            }
        }
    });
    let mut commands_open = true;
    let mut mark = Duration::ZERO;
    let mut paused = false;
    let mut played = 0usize;
    let mut unavailable = 0usize;
    // Set once any track actually reaches the output. An `Ended` event is no proxy for it: a
    // track the user skips with `n` played without ever ending.
    let mut started = false;
    let mut failure = None;

    println!("commands: p pause/resume · n next · b back · q quit");

    loop {
        tokio::select! {
            event = events.next() => {
                let Some(event) = event else {
                    // Every other way out of the loop says what happened first, so the engine
                    // dropping its stream here means playback stopped before it was done.
                    println!("the engine is gone");
                    failure = Some(anyhow::anyhow!("the engine stopped before playback ended"));
                    break;
                };
                match event {
                    PlaybackEvent::Position { at, .. } => {
                        if at >= mark + POSITION_EVERY {
                            mark = at;
                            println!("  … {}", clock(at));
                        }
                    }
                    PlaybackEvent::Ended { id } if stale(&order, &id) => {
                        println!("  … ignoring an ended event for a track that no longer plays");
                    }
                    PlaybackEvent::Ended { .. } => {
                        played += 1;
                        println!("— {} ended", current_name(&order));
                        if args.limit.is_some_and(|limit| played >= limit) {
                            println!("played {played} tracks, as asked");
                            break;
                        }
                        if !step(&mut order, player.as_ref())? {
                            println!("queue finished");
                            break;
                        }
                        paused = false;
                        mark = Duration::ZERO;
                    }
                    PlaybackEvent::Unavailable { id, .. } if stale(&order, &id) => {
                        println!("  … ignoring an unavailable event for a track that no longer plays");
                    }
                    PlaybackEvent::Unavailable { timed_out, .. } => {
                        unavailable += 1;
                        println!(
                            "— {} unavailable{}",
                            current_name(&order),
                            if timed_out { " (timed out)" } else { "" },
                        );
                        if !step(&mut order, player.as_ref())? {
                            println!("queue finished");
                            // A queue that ended without a single track reaching the output
                            // never played anything, which a smoke test reports as a failure.
                            if !started {
                                failure = Some(anyhow::anyhow!(
                                    "no track could be played: {unavailable} unavailable"
                                ));
                            }
                            break;
                        }
                        paused = false;
                        mark = Duration::ZERO;
                    }
                    PlaybackEvent::Refused
                    | PlaybackEvent::Gated
                    | PlaybackEvent::Unsubscribed { .. }
                    | PlaybackEvent::Blocked
                    | PlaybackEvent::OutputChanged { .. } => {
                        println!("playback cannot go on: {event:?}");
                        failure = Some(anyhow::anyhow!("playback cannot go on: {event:?}"));
                        break;
                    }
                    PlaybackEvent::Playing { .. } => {
                        started = true;
                        println!("{event:?}");
                    }
                    event => println!("{event:?}"),
                }
            }
            line = lines.recv(), if commands_open => {
                match line {
                    Some(line) => match line.trim() {
                        "p" => {
                            paused = !paused;
                            match paused {
                                true => player.pause(),
                                false => player.play(),
                            }
                            println!("— {}", if paused { "paused" } else { "resumed" });
                        }
                        "n" => {
                            if step(&mut order, player.as_ref())? {
                                paused = false;
                                mark = Duration::ZERO;
                            } else {
                                println!("queue finished");
                                break;
                            }
                        }
                        "b" => match order.previous() {
                            Some(track) => {
                                announce(&track);
                                cue(player.as_ref(), &track)?;
                                paused = false;
                                mark = Duration::ZERO;
                            }
                            None => println!("nothing plays before this"),
                        },
                        "q" | "quit" => break,
                        "" => {}
                        other => println!("unknown command '{other}' — the keys are p, n, b, q"),
                    },
                    None => commands_open = false,
                }
            }
        }
    }

    player.stop();
    session.sign_out();
    println!(
        "played {} track{}",
        played,
        if played == 1 { "" } else { "s" }
    );
    // A host that runs this as a smoke test has to see failed playback in the exit status,
    // while a normal quit or the end of the queue stays successful.
    match failure {
        Some(error) => Err(error),
        None => Ok(()),
    }
}

/// Whether `id` names something other than the track the order says plays now, which makes an
/// `Ended` or `Unavailable` event a leftover from the track the user just skipped.
fn stale(order: &Order<()>, id: &Option<headless::music::TrackId>) -> bool {
    id.as_ref() != order.current().and_then(|track| track.id.as_ref())
}

/// The folder to scan and the flags that shape the run.
fn parse_args() -> Result<Args> {
    let mut folder = None;
    let mut data = None;
    let mut limit = None;
    let mut shuffle = false;
    let mut rest = std::env::args().skip(1);
    while let Some(arg) = rest.next() {
        match arg.as_str() {
            "--shuffle" => shuffle = true,
            "--data" => {
                data = Some(PathBuf::from(rest.next().context("--data needs a folder")?));
            }
            "--limit" => {
                let value = rest.next().context("--limit needs a count")?;
                let count: usize = value.parse().context("--limit wants a whole number")?;
                if count == 0 {
                    bail!("--limit wants at least one track");
                }
                limit = Some(count);
            }
            "-h" | "--help" => {
                println!("{HELP}");
                std::process::exit(0);
            }
            _ if arg.starts_with('-') => bail!("unknown option '{arg}'"),
            _ => {
                if folder.is_some() {
                    bail!("one music folder at a time");
                }
                folder = Some(PathBuf::from(arg));
            }
        }
    }
    Ok(Args {
        folder: folder.context("name the music folder to play, or --help")?,
        data,
        limit,
        shuffle,
    })
}

/// The one provider this example registers, built the way `sonora`'s `main` builds it. A real
/// host adds the streaming providers to the same `Session::new` call.
fn local_provider(data: Option<PathBuf>) -> Arc<dyn music::MusicProvider> {
    let provider = match data {
        Some(dir) => local::LocalProvider::new(
            dir.clone(),
            storage::Database::at(dir.join("state.sqlite")),
            storage::Cache::at(dir.join("cache.sqlite")),
        ),
        None => local::LocalProvider::new(
            dirs::cache_dir()
                .unwrap_or_else(std::env::temp_dir)
                .join("sonora"),
            storage::Database::standard(),
            storage::Cache::standard(),
        ),
    };
    Arc::new(provider)
}

/// Prints the track about to play.
fn announce(track: &Track) {
    println!(
        "▶ {} — {} · {}",
        track.name,
        track.artists,
        clock(track.duration)
    );
}

/// Loads `track` at the top of the engine.
fn cue(player: &dyn music::Player, track: &Track) -> Result<()> {
    let id = track
        .id
        .as_ref()
        .context("the queue produced a track with no id")?;
    player
        .load(id, Duration::ZERO, false)
        .context("cannot load the track")
}

/// Moves the order on and loads what comes next, answering false once the queue has run out.
fn step(order: &mut Order<()>, player: &dyn music::Player) -> Result<bool> {
    let Some(track) = order.advance() else {
        order.finish();
        return Ok(false);
    };
    announce(&track);
    cue(player, &track)?;
    Ok(true)
}

/// The name of the track the order says is current, for event lines.
fn current_name(order: &Order<()>) -> &str {
    order.current().map_or("?", |track| track.name.as_str())
}

/// `3:27` for a duration, the way a player bar reads it.
fn clock(at: Duration) -> String {
    let secs = at.as_secs();
    format!("{}:{:02}", secs / 60, secs % 60)
}
