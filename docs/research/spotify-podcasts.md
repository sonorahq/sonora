# Spotify podcasts: how the desktop client does it

Research for [sonorahq/sonora#2217](https://github.com/sonorahq/sonora/issues/2217).
Target: Spotify for Windows 1.3.12.2781, studied statically first and then checked with
read-only requests (see Live check).

## Method

- `Apps/xpui/*.js`, the web UI the desktop shell loads. It holds the GraphQL operations, the
  extension kind enum and the Esperanto clients the UI calls.
- `Spotify.dll`, the native core. It embeds serialized `FileDescriptorProto`s. A small script
  (`extract_protos.py`, scratch) walks every `\x0a<len><name>.proto` blob and prints the
  messages, giving exact field numbers instead of guesses. Its strings give the backend paths.

## What the UI talks to

The desktop UI never calls a podcast backend itself. It calls Esperanto services that the
native core serves in process:

| Esperanto service | Use in the UI |
| --- | --- |
| `spotify.show_esperanto.proto.ShowService` | `getDecorate` for shows and episodes, with a policy of fields (`link`, `name`, `publisher`, `covers`, extensions) |
| `spotify.resumption_progress_esperanto.proto.ResumptionProgress` | `getState`, `subState`, `getDetails` for resume position and played state |
| `spotify.podcast_paywalls_esperanto.proto.PodcastPaywalls` | paid shows |
| `hm://show-access/update/json` (pubsub) | show access changes |

Those services are not reachable from outside the client, so Sonora has to call what the core
calls. The core's backends are below.

## Backends Sonora can call

All on spclient, the host Sonora already uses.

| Need | Backend | Notes |
| --- | --- | --- |
| Show metadata | `POST /extended-metadata/v0/extended-metadata`, kind `SHOW_V4 = 11` | Payload `spotify.metadata.Show`. Already wired in `spotifyapis`, only the kind and message are missing. |
| Episode metadata | same, kind `EPISODE_V4 = 12` | Payload `spotify.metadata.Episode`. |
| Show page parts | kinds `SHOW_V4_BASE = 17`, `SHOW_V4_EPISODES_ASSOC = 18` | Payload of 18 is not in any embedded descriptor. Unknown until a live call. |
| Rich description | kind `PODCAST_HTML_DESCRIPTION = 13` | |
| Access, playability | kinds `SHOW_ACCESS = 31`, `PLAYABILITY = 78` | Paywalled shows. |
| Transcripts, rating | kinds `EPISODE_TRANSCRIPTS = 21`, `PODCAST_RATING = 37` | Later. |
| Resume points | `POST /herodotus/spotify.resumption.v1.CurrentStateService/ListCurrentStates` | Paged list of every URI with a resume point. |
| Resume points | `POST /herodotus/spotify.resumption.v1.ResumePointRevisionService/{ListResumePointRevisions,CreateResumePointRevision,BatchCreateResumePointRevisions}` | Read and write one episode's position, finished state. |
| Saved shows | `POST /collection/v2/paging` and `/write` | Already wired. The set name still needs a live check. |
| Your Episodes | `spotify:user:{user}:collection:your-episodes` | Context URI; its collection set needs a live check. |
| Audio | `GET /storage-resolve/files/audio/interactive/{file-id}` plus an AP audio key | Same as tracks: `Episode.audio` lists `AudioFile`s with the same `Format` enum. |

Sources: the kind numbers come from the `xpui` enum (`EPISODE_V4=12`, `SHOW_V4=11`, …); the
herodotus paths and `resumption.v1` messages from `Spotify.dll` strings and descriptors.

## Exact messages (from `metadata.proto`, package `spotify.metadata`)

```proto
message Show {
  optional bytes gid = 1;
  optional string name = 2;
  optional string description = 64;
  optional string publisher = 66;
  optional string language = 67;
  optional bool explicit = 68;
  optional ImageGroup cover_image = 69;
  repeated Episode episode = 70;          // gids only when nested
  repeated Copyright copyright = 71;
  repeated Restriction restriction = 72;
  optional MediaType media_type = 74;     // MIXED 0, AUDIO 1, VIDEO 2
  optional ConsumptionOrder consumption_order = 75; // SEQUENTIAL 1, EPISODIC 2, RECENT 3
  optional string trailer_uri = 83;
  optional bool is_audiobook = 89;
}

message Episode {
  optional bytes gid = 1;
  optional string name = 2;
  optional sint32 duration = 7;           // ms
  repeated AudioFile audio = 12;
  optional string description = 64;
  optional sint32 number = 65;
  optional Date publish_time = 66;
  optional ImageGroup cover_image = 68;
  optional string language = 69;
  optional bool explicit = 70;
  optional Show show = 71;
  repeated VideoFile video = 72;
  repeated AudioFile audio_preview = 74;
  repeated Restriction restriction = 75;
  optional bool allow_background_playback = 81;
  optional string external_url = 83;      // hosted elsewhere: plain MP3 over HTTP
  optional EpisodeType type = 87;         // FULL 0, TRAILER 1, BONUS 2
  optional bool is_audiobook_chapter = 96;
}
```

`spotify.resumption.v1.ResumePoint` is a oneof of `position` (Duration, 2), `started` (3),
`finished` (4), `marked_as_finished` (8), `unmarked_as_finished` (9), plus `resume_point_id = 1`.
`ListCurrentStatesRequest { user_id = 1; page_size = 2; page_token = 3; filter = 4; }` answers
`CurrentState { uri = 1; repeated ResumePointRevision resume_point_revisions = 2; }`.

## Second pass (REA 7.1.0, `Spotify.dll` strings and Sonora's own code)

| Question | Answer | Evidence |
| --- | --- | --- |
| Collection sets | The core knows only `collection`, `ban`, `artistban`, `ylpin`, `ignoreinrecs`, `concerts`, `prerelease`, `markedasfinished`, `notinterested`, `playcontextbans`, `snoozedrecs`. There is no `show` or `listenlater` set, so followed shows and Your Episodes are `spotify:show:` and `spotify:episode:` items of `collection`, and episodes the user marked finished go to `markedasfinished`. | One contiguous string table at `Spotify.dll` `0x1b30cd4`; `CollectionShowEntry` and `CollectionEpisodeEntry` descriptors. Inference: the set is the one item type lives in, not observed on the wire. |
| Sonora today | `spotify::collection::saved_collection` already pages all of `collection` and keeps only tracks and albums, so shows and saved episodes arrive and are dropped. | `crates/spotify/src/collection.rs` |
| `ListCurrentStates.filter` | CEL over the `CurrentState` as `cs`: `cs.resume_point_revisions.exists(revision, revision.update_time > timestamp('%s'))`, for incremental sync. Omit it for a full read. | String at `0x1b8c1a0`; the only `cs.` expression in the binary. |
| Audio key for an episode | The AP key request (`0x0c`) carries a 16-byte gid and a 20-byte file id with no type field, and an episode gid is 16 bytes, so the same `AudioKeys::get` should work. | `crates/spotifyapis/src/access_point.rs`; inference, not observed. |
| Soloist | Spotify's standalone player reports episode URIs to Sonora; `desk.rs` `hand` drops anything that is not `spotify:track:`. Sending it a `spotify:episode:` play command is the open question. | `crates/soloist/src/desk.rs` |

## Third pass (Ghidra 12.2 through REA)

- The extension kind names only appear inside the serialized `ExtensionKind` enum descriptor
  (`0x1e13287`), never as standalone strings code points at, so the core dispatches on the
  numbers and the payload decoder cannot be found from a string. A full import of
  `Spotify.dll` needs more than Ghidra's default heap.
- The same enum has a newer kind, `SHOW_EPISODES_ASSOC = 47`, next to
  `EPISODE_DESCRIPTION = 44`, `EPISODE_HTML_DESCRIPTION = 45` and `EPISODE_PLAYABILITY = 46`.
- `ShowService.GetShow` takes a sort order, a query filter (unplayed, in progress, in Your
  Episodes) and a range, so the core sorts, filters and pages a show's episodes itself. It holds
  the whole episode list locally, which fits `Show.episode` (field 70) being complete.

## Live check (2026-12-10)

Read-only calls with the signed-in Sonora account, through the ignored probe
`crates/probe/src/live/podcasts.rs` (`cargo test -p probe podcast_wire -- --ignored --nocapture`).
These supersede the inferences above where they disagree.

| Question | Observed |
| --- | --- |
| Episode list of a show | `SHOW_V4` of The Joe Rogan Experience (102 KB) lists **2797** episodes in `Show.episode` (70), newest first. Each nested entry carries its gid (1), `publish_time` (66) and an undeclared field **89, the episode number** (2595, 2594, …). No cap, so this is the episode list. |
| Kinds 18 and 47 | Neither returns a payload for that show. Not needed. |
| `Date` | Its fields are `sint32`, zigzag encoded: `4052, 24, 18, 36, 0` is 2026-12-09 18:00. |
| Newest entry | The first gid (#2595) has no `EPISODE_V4` yet: a scheduled episode. Skip entries without metadata. |
| `Episode` | `#2594` has 4 `audio` files, formats 12, 8, 0 and 10; `0` is `OGG_VORBIS_96`, the one Sonora already decodes. No `external_url`. Also undeclared 89 (number), 103 (licensor URI). |
| Followed shows | Set **`show`**, not `collection`. `collection` holds no shows or episodes. |
| Your Episodes | Set **`listenlater`**: answers 200. Sets the server does not know (`episode`, `yourepisodes`, `your-episodes`, `listen-later`, `podcast`) answer 403. |
| Finished | Set `markedasfinished` answers 200. |
| Resume points | `ListCurrentStates` with no filter answers 20 per page and a next token. Snapshots are `position` (seconds) or `started`. |
| Audio key | Denied for the episode's files **and** for a song's files through the same probe connection, so the refusal is not about episodes. Episodes follow the same path as songs: whatever plays songs (native keys or Soloist) plays episodes. |

The earlier inference that shows and episodes live in `collection` was wrong; the string table
in the core lists only the sets the core treats specially.

## Still open

1. Soloist playing a `spotify:episode:` command, to try once episodes reach the queue.

## How it maps onto Sonora

- `spotifyapis`: add `ShowV4`, `EpisodeV4`, `PodcastHtmlDescription` to `ExtensionKind`, the
  `Show`/`Episode` messages, and a `herodotus` module for resume points.
- `music`: an optional `Podcasts` feature (`music::features`), so YouTube Music and Apple can
  register later without touching `MusicApi`. Shows ride on `ItemId`, episodes on `TrackId`.
- `spotify`: implement the feature; episodes play through the existing `engine::Fetch` path
  (storage-resolve + audio key), and `external_url` episodes through `sound::stream` as plain
  HTTP.
- `state`: a podcasts entity holding followed shows and resume points; playback writes the
  position back on pause, seek and stop.
- `views`: a show page (header, description, episode list with progress), a Podcasts library
  shelf, and the episode row in the queue and player.
