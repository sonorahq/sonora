# cli

Sonora's command line: control a running Sonora from a terminal or a script. 
It is the same `sonora` binary the app starts from, so there is nothing else to install.

```sh
sonora toggle
sonora current | jq .track.title
sonora search crescent shaped depression | fzf | awk '{print $NF}' | xargs sonora play-next
```

## Commands

| Command | What it does |
|---|---|
| `sonora` | Start Sonora, or bring the running one to the front |
| `sonora <file\|link>...` | Play files, or open a provider's link, as a file manager's "Open With" does |
| `sonora play` / `pause` / `toggle` | Resume, pause, or switch between the two |
| `sonora play <file\|link>...` | Play now; the rest of the queue carries on after |
| `sonora play -s <query> [-t TYPE]` | Find the best hit of a search and play it now |
| `sonora next` / `prev` | Skip to the next track, or go back to the previous one |
| `sonora seek <0-100\|TIME\|±STEP>` | Jump to a percent of the current track, a time such as `1:30`, or a step such as `+10` |
| `sonora current` | Print what plays now as JSON, or `null` when nothing is loaded |
| `sonora queue` | Print the queue: what played, what plays and what follows, without changing it |
| `sonora queue remove <uid>` | Remove the upcoming queue row with that id |
| `sonora queue move <uid> <gap>` | Move an upcoming row to a gap, counting from 0 |
| `sonora queue clear` | Drop everything queued after the current track |
| `sonora lyrics` | Print the lyrics of the current track, without looking any up |
| `sonora like [on\|off\|toggle]` | Print or change whether the current track is a favorite |
| `sonora playlist list` | List your playlists |
| `sonora playlist tracks <id>` | List every track of a playlist |
| `sonora playlist play <id>` | Play a playlist now; the rest of the queue carries on after |
| `sonora playlist create <name> [--tracks ID...] [--local]` | Create a playlist, optionally with tracks |
| `sonora playlist rename <id> <name>` | Rename a playlist |
| `sonora playlist public <id> on\|off` | Change a playlist's visibility |
| `sonora playlist add <id> <track>...` | Add tracks to a playlist |
| `sonora playlist remove <id> <track>...` | Remove tracks from a playlist |
| `sonora playlist delete <id>` | Delete a playlist |
| `sonora watch [--position]` | Print what plays again on every change, one line of JSON each, until stopped |
| `sonora volume [N\|+N\|-N]` | Print the volume, set it from 0 to 100, or step it |
| `sonora mute [on\|off\|toggle]` | Print or change whether playback is muted |
| `sonora shuffle [on\|off\|toggle]` | Print shuffle, or switch it |
| `sonora repeat [off\|all\|one]` | Print repeat, or set it |
| `sonora add <file\|link>...` | Queue after the tracks queued by hand |
| `sonora add --at N <file\|link>...` | Queue at position `N`: 1 plays next, 2 leaves one track ahead |
| `sonora play-next <file\|link>...` | Queue right after the current track |
| `sonora add -s <query> [-t TYPE]` | Queue the best hit of a search, the one `search` lists first |
| `sonora play -s <query> --local` | Search the local library instead of the current provider; `add` and `play-next` take `--local` too |
| `sonora search <query> [-t TYPE] [-n N]` | Search the current provider |
| `sonora home` | List the current Home shelves |
| `sonora providers` | List the providers and which one is current |
| `sonora provider [slug]` | Print the current provider, or switch to one that has an account |
| `sonora outputs` | List the audio output devices and which one is chosen |
| `sonora output [device]` | Print the chosen output device, or play on another one |
| `sonora completions <shell>` | Print a completion script for bash, zsh, fish, elvish or PowerShell |
| `sonora -v` | Print the version |

`TYPE` is `song`, `album`, `artist` or `playlist`; `-s` takes a song unless told otherwise. `sonora <command> --help` describes each one.

`--local` (`-l`) finds the best match in the local library with the same ranking the search page uses, and asks no provider. An album, artist or playlist queues all of its local songs. With no match, the command prints `nothing found for '<query>'`, exits with 1 and leaves playback as it is.

`like` prints `on` or `off`; `--json` prints the state as a boolean. `on` and `off` are
idempotent, and `toggle` flips the current track's favorite state. The same state appears in
`sonora current` as `liked`.

`mute` prints `on` or `off`; `--json` prints a boolean. Muting remembers the current volume for
unmute, and a volume change while muted clears that remembered level.

Playback commands go to the device that has playback, so while Sonora steers another device over
Spotify Connect, that device is the one that pauses or skips.

### Playlists

`sonora playlist list --json` prints each playlist's `id`, which the other actions take, and
`editable`, which is `true` when you can add and remove its tracks. Right after Sonora starts, the
command waits until the playlists have loaded. Track arguments are provider track ids, the `id`
field of `sonora search --json`.

`create`, `rename`, `public`, `add` and `delete` answer once the provider has made the change. If the
provider refuses it, the command prints `could not change the playlist` and exits with 1. `remove`
answers earlier, because the app shows an Undo toast before it sends the removal to the provider.
Use `--local` on `create` to make the playlist in the local library. A local playlist only takes
files, and a provider's playlist only takes that provider's tracks.

`playlist tracks` lists the tracks in playlist order with the fields of `track` in `sonora current`.
A track that was added twice is listed twice. The answer comes from Sonora's cache while the cached
playlist is current, and from the provider otherwise. Changes made with `add` and `remove` are
included.

```sh
# is the current track already in this playlist?
sonora playlist tracks "$id" --json | jq --arg track "$(sonora current | jq -r .track.id)" 'any(.id == $track)'
```

### Queueing

`play`, `add` and `play-next` take files and links together, and play or queue them in the order
given. `play` puts them right after the current track and skips to them, as `play-next` and then
`next` would, so the queue carries on once they end:

- A relative path is taken from the folder the command runs in. A file that does not exist is
  refused before anything is sent.
- A link has to belong to the current provider: a track, an album, a playlist or an artist, whose
  top tracks are queued. A link of another provider is refused with both names, switch first with
  `sonora provider`.
- Everything is fetched before anything is queued. When one item fails, nothing is queued and the
  command says which item it was.
- `add --at N` puts the items at a 1-based position in the upcoming queue: `1` is the same as
  `play-next`, `2` leaves one upcoming track ahead, and a position past the end appends. Suggested
  tracks do not count, so a position never lands among them. It works with `-s` too, as in
  `sonora add -s "one more time" --at 2`.

`sonora queue --json` gives every row a `uid`, the id `queue remove` and `queue move` take. Keep
the `uid` instead of a row number: positions change as tracks play. A gap counts from the current
track, so `0` puts the row next and a gap past the end appends. While another device has playback
its queue is the one on show, with no `uid`, and queue edits are refused.

### Output device

`sonora output` takes an `id` or a `name` from `sonora outputs`, or `default` to follow the system.
It answers once the device has opened. A device that does not open leaves playback where it was,
and the command exits with 1.

```sh
sonora outputs --json         # [{"id":"…","name":"USB DAC","detail":null,"current":true,"system":false,"direct":false},…]
sonora output "USB DAC"
sonora output --json          # the chosen device, or null while Sonora follows the system
```

`system` marks the system's default device. `direct` marks an entry that Sonora opens exclusively
for bit-perfect output. It can have the same name as the shared entry, so pass its `id`.

### Seeking

`seek` takes a bare number as a percent, as it always has, a time as `1:30` or `1:02:03`, and a
step from where the track plays as `+10`, `-10` or `-1:30`, in seconds. A step stays inside the
track, so `-10` near the start goes back to it. Bound to keys, as in Hyprland:

```
bind = SUPER, right, exec, sonora seek +10
bind = SUPER, left, exec, sonora seek -10
```

### Home

`sonora home --json` returns the current Home shelves in order, starting with Quick picks when
available. Each shelf has a `title` and an array of `items` with the same fields as search hits.
The snapshot considers the first 24 shelves and the first 24 cards on each.
Only items with a share link are listed, and empty shelves are skipped. The command reads the
running app without refreshing it. While Home loads, the array may be partial or empty.

### Searching

The words of a query need no quotes, `sonora search one more time` works as it is. Quote them
when they hold characters the shell reads first, such as `'`, `?`, `&` or `!`:

```sh
sonora play -s "What's Up?"
```

`search` ranks the provider's answers against your library the way the search page does. Each row
ends in the link `add` and `play-next` take:

```
type    title          by         length  link
song    One More Time  Daft Punk  5:20    https://open.spotify.com/track/…
album   Discovery      Daft Punk          https://open.spotify.com/album/…
```

Hits without a link to act on, such as an artist no provider id names, are left out. With
`--json`, every hit also carries its provider `id`, which the `playlist` commands take.

### Output

Text is for reading: a bare word for a single value, a table with a header for a list. `current`
is JSON either way.

`--json` prints any answer as one line of JSON for a script, without an envelope:

```sh
sonora volume --json          # 80
sonora providers --json       # [{"slug":"spotify","stored":true,"current":true},…]
sonora search daft punk --json | jq -r '.[0].link'
```

`current` answers:

```json
{
  "state": "playing",
  "track": {
    "id": "…",
    "title": "One More Time",
    "artists": ["Daft Punk"],
    "album": "Discovery",
    "cover": "https://…",
    "duration": 320,
    "link": "https://…"
  },
  "position": 75,
  "volume": 80,
  "shuffle": false,
  "repeat": "off",
  "provider": "subsonic",
  "liked": true,
  "origin": { "kind": "album", "id": "…", "name": "Discovery" },
  "audio": {
    "codec": "flac",
    "sample_rate": 44100,
    "bit_depth": 16,
    "bitrate": null,
    "transcoded": false,
    "output_device": "USB DAC"
  }
}
```

`queue` answers a read-only snapshot in play order, without mutating playback or fetching
anything from a provider. Each track carries `id`, `title`, `artists`, `album`, `cover`,
`duration` and `link`, and a `kind`: `context` for the collection being played, `queued` for a track added
by hand, or `suggested` for a recommendation, when that is known. While another device is
steered over Spotify Connect, only the tracks whose metadata Sonora has already read are
listed. At most 100 previous and 100 upcoming tracks are listed (`wire::QUEUE_LIMIT`), most
recent previous and next upcoming first in play order, with `truncated` set when either was cut:

```sh
sonora queue
sonora queue --json | jq '.upcoming[].track.title'
```

```json
{"previous":[],"current":{"track":{"id":"…","title":"One More Time","artists":["Daft Punk"],"album":"Discovery","cover":"https://…","duration":320,"link":"https://…"},"kind":"context","uid":"sonora-4514d84b51f6a941"},"upcoming":[],"truncated":false}
```

An empty queue prints `Queue is empty.` as text, and the same shape with empty lists and a
`null` current as JSON.

`state` is `playing`, `paused`, `loading` or `idle`. Times are whole seconds, the volume a percent.
`provider` is the slug `sonora providers` lists, `local` for a file. `link` is the track's web page
at the provider, `null` for a file, a radio station or a track without one. `origin` is what the track was
queued from, `null` when it was queued on its own; its `kind` is `album`, `playlist`, `artist`,
`radio`, `liked` or `local`.

`audio` says how the track reaches the output, and whatever Sonora does not know in it is `null`:

- `codec` is `flac`, `alac`, `pcm`, `aac`, `vorbis`, `mp3` or `opus`, as the stream arrives. A
  lossless one has a `bit_depth`, a lossy one a `bitrate` in kilobits a second.
- `sample_rate` is the rate the track decodes to in hertz, before Sonora resamples it to the
  device's.
- `transcoded` is whether a Subsonic or Jellyfin server converted its file before sending it. It is
  `false` for a file sent as it is, a Plex track and a local file, and `null` for a service that
  streams its own encodes, such as Spotify.
- `output_device` is the device's name in the app's output picker.

The whole of `audio` is `null` while another device plays. The codec arrives a moment after a track
starts loading, as another line of `watch`:

```sh
sonora current --json | jq -r '.audio.output_device'
sonora watch | jq --unbuffered -r 'select(.audio.transcoded) | .track.title'
```

### Watching

`watch` prints what plays as `current` does, then again on every change of the track, the state,
the volume, shuffle, repeat or the `audio`, one line of JSON each, for a status bar to follow
without asking every second. `--position` also prints a line every second while a track plays, for a
clock.

```sh
sonora watch | jq --unbuffered -r '.track.title // ""'
sonora watch --position > nowplaying.json    # read by a stream overlay
```

A line is `null` while nothing is loaded. It runs until stopped, and ends with code 0 when Sonora
quits. With nothing reading its lines any more, as after `| head -1`, it ends at its next line, as
`tail -f` does, so within a second with `--position` and at the next change without.

### Exit codes

| Code | Meaning |
|---|---|
| 0 | Done |
| 1 | Sonora refused the command, or did not answer |
| 2 | The command line is wrong; nothing was sent |
| 3 | Sonora is not running |

A command never starts Sonora: with none running it exits with 3.

### Completions

```sh
sonora completions bash > ~/.local/share/bash-completion/completions/sonora
sonora completions zsh > "${fpath[1]}/_sonora"
sonora completions fish > ~/.config/fish/completions/sonora.fish
```

## How it works

A command starts a second, short-lived `sonora` process. It reads the command line, sends the
command to the running Sonora over the instance socket, prints the answer and exits. It never
opens a window, a log file or a runtime.

```
sonora next                                     running Sonora
───────────                                     ──────────────
cli::parse  → CommandType::Remote               single::serve reads one line
single::connect, wire::exchange   ── request ─▶ state::Control::answer
                                                  → Playback, Queue, Session, Library
print, exit with its code         ◀── reply ───
```

The socket is the one that keeps Sonora to a single instance. It lives where only your account
can reach it:

| Platform | Socket |
|---|---|
| Linux | `$XDG_RUNTIME_DIR/sonora.sock`, or `$XDG_RUNTIME_DIR/app/<id>/` in Flatpak |
| macOS | the per-user temporary folder |
| Windows | the named pipe `sonora.sock`, open to your account only |

A debug build uses `sonora-dev.sock`, so it never talks to an installed Sonora.

A Flatpak Sonora is reached from inside its sandbox, so run commands through it:
`flatpak run <id> next`.

### Protocol

One line of JSON each way: the request, then the reply. A watch is the one exception: its reply
comes again on every change, on the same connection, until the command line hangs up.

```
→ {"v":2,"body":{"playback":"next"}}
→ {"v":2,"body":{"playback":{"volume":{"by":5}}}}
→ {"v":2,"body":{"queue":"snapshot"}}
→ {"v":2,"body":{"queue":{"add":[{"search":{"text":"one more time","kind":"song"}}]}}}
→ {"v":2,"body":{"watch":{"position":false}}}
← {"v":2,"body":"done"}
← {"v":2,"body":{"value":{"volume":80}}}
← {"v":2,"body":{"failed":{"no-account":"Deezer"}}}
```

`v` is `wire::VERSION`. A line of another version is refused before its body is read, so an older
or newer Sonora never misreads a command. Bump it on any change an older Sonora would misread.
The types of `body` are `commands::Request` and `wire::Reply`; they are the contract, so a field
is added, never renamed or removed, without a bump.

A line that does not start with `{` is the older hand-off of files and links, one per line, which
a file manager's launch still uses.

## Layout

| File | What it holds |
|---|---|
| `args.rs` | The clap command line, kept apart from the protocol types and turned into a `CommandType` |
| `commands.rs` | `CommandType`, and the `Request` sent over the socket |
| `wire.rs` | The envelope, `Reply`, the answer types and `Failure` |
| `run.rs` | Sending a request, printing the answer, exit codes |
| `item.rs` | Telling paths from links, and `file://` URIs |

Outside this crate:

- `crates/state/src/control.rs` carries a `Request` out against the app's state.
- `crates/sonora/src/single.rs` is the socket, `crates/sonora/src/console.rs` the Windows
  console, and `main.rs` calls `cli::parse` before anything else starts.

The crate knows nothing of GPUI or of the app's state, so it can be built and read on its own.

### Adding a command

1. Add the variant to its group in `commands.rs`, with a `///` naming the command it stands for.
2. Add the subcommand to `Sub` in `args.rs` and map it in `into_command`.
3. Carry it out in `state::Control`. Go through `Playback` for anything that plays, read the
   `shown_*` values, and answer only once the work is done.
4. If it answers with something new, add a `wire::Value` and print it in `run::show` and
   `run::json`.
5. List it in the table above.

## Backlog

- **Messages through Fluent.** Errors, table headers, statuses and `--help` are in English in
  the code for now. They move to `assets/i18n/en-US/main.ftl`, in the language the running
  Sonora uses or, for `--help` with none running, the system's.

`lyrics` answers what Sonora already holds for the track shown, on the steered device while
another is steered over Spotify Connect, and never looks anything up. Its `state` is `ready`,
`loading`, `missing`, `instrumental`, `failed`, `disabled` when lyrics are off in the settings, or
`idle` when nothing is loaded; only `ready` has `lines`. A synced text gives each line the time it
starts at in milliseconds (`start_ms`, `null` for plain lyrics), and `current` and `next` are the
line sung now and the one after it, picked from the playback position when the command runs.
Before the first line `current` is `null`, and after the last `next` is. A line carries its
`romanized` form when its script has one. At most 500 lines are listed (`wire::LYRICS_LIMIT`),
with `truncated` set when there were more; `current` and `next` are picked before the cut. The
text form prints one line each, with its time when synced and its romanization under it:

```sh
sonora lyrics
sonora lyrics --json | jq -r .current.text
```

```json
{"state":"ready","source":"lrclib","instrumental":false,"synced":true,"current":{"start_ms":62500,"text":"…","romanized":null},"next":{"start_ms":65000,"text":"…","romanized":null},"lines":[{"start_ms":62500,"text":"…","romanized":null}],"truncated":false}
```
