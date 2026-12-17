# YouTube Music podcasts: how the web client does it

Research for [sonorahq/sonora#2217](https://github.com/sonorahq/sonora/issues/2217), the YouTube
Music half. `ytmusic-rs` has no podcast support, but `YtMusic::execute` reaches any InnerTube
endpoint, so everything below can live in `crates/youtube` the way `subscriptions.rs` reads the
library artists. Checked with the ignored probe `crates/probe/src/live/youtube_podcasts.rs`
(`cargo test -p probe youtube_podcast -- --ignored --nocapture --skip youtube_podcasts_through_the_provider`),
signed out, against The Wild Project. `youtube_podcasts_through_the_provider` needs a YouTube
Music session stored by Sonora, signed in or as a guest.

## Ids

| Thing | Id | Notes |
| --- | --- | --- |
| Show | `MPSP` + playlist id (`MPSPPLzuFY9Ixj9Z4G5-…`) | Page type `MUSIC_PAGE_TYPE_PODCAST_SHOW_DETAIL_PAGE`. The bare playlist id is the show's episode list. |
| Episode | a video id; its page is `MPED` + video id | Page type `MUSIC_PAGE_TYPE_NON_MUSIC_AUDIO_TRACK_PAGE`, `musicVideoType` `MUSIC_VIDEO_TYPE_PODCAST_EPISODE`. |
| Publisher | a channel id (`UC…`) | The header's `straplineTextOne` links it. |

The provider keeps the show id as `MPSP…` and the episode id as the video id, so the crate tells
them apart by the id kind it reads, never by a prefix in `state` or `views`.

## Search

`search` with these `params` (the chips of an unfiltered search):

| Filter | `params` |
| --- | --- |
| Podcasts | `EgWKAQJQAWoQEBEQEBADEAUQBBAJEAoQFQ%3D%3D` |
| Episodes | `EgWKAQJIAWoQEBEQEBADEAUQBBAJEAoQFQ%3D%3D` |

An unfiltered search already lists shows (`MPSP…`) and episodes (`MPED…`) among its results.

## Show page (`browse` `MPSP…`)

- `musicResponsiveHeaderRenderer`: title, square cover (`pl_c/<playlist>/studio_square_thumbnail`,
  up to 544 px), publisher in `straplineTextOne`, the description in a
  `musicDescriptionShelfRenderer`, and a Save to library toggle.
- Episodes: `musicShelfRenderer` of `musicMultiRowListItemRenderer`, 20 a page, then a
  `nextContinuationData` token. Each row carries:
  - the video id (`onTap.watchEndpoint.videoId`) and the `MPED…` page in the title run;
  - the title, and the full description in `description.runs`;
  - a 16:9 thumbnail (`hq720`, up to 853×479), which is the wide cover;
  - `subtitle`: views and a **relative** date (`5h ago`), in the session's language;
  - `playbackProgress.musicPlaybackProgressRenderer`: the length as text (`2 hr 30 min`),
    `playbackProgressPercentage` and a `playedText`, which is where a signed-in account's
    progress shows;
  - a menu with Play next and Add to queue.
- A chip menu sorts the list: Latest, Oldest, Popular. Each is a
  `browseSectionListReloadEndpoint` continuation.

## Episode page (`browse` `MPED…`)

The same header fields (title, show in `straplineTextOne`, relative date, progress) and the
description with its links as runs.

## Player

`player` answers for an episode like for any video: `best_audio` found itag 140 (AAC), and
`videoDetails` gives `lengthSeconds`, the channel and `musicVideoType`. The absolute publish
date is only in `microformat.microformatDataRenderer.publishDate`
(`2026-12-10T08:00:08-08:00`), one request per episode. Sonora's YouTube playback plays a video
id already, so episodes need no new playback path, and `report_play` records them in history.

## Signed in (not checked live yet)

| What | How the web client does it |
| --- | --- |
| Followed shows | `browse` `FEmusic_library_non_music_audio_list`. |
| Save / unsave a show | The header toggle; expected to be `like/like` and `like/removelike` on the playlist id, like saving a playlist. |
| Episodes for later | The auto playlist `SE`, which `client.rs` already leaves out of the playlists. |
| New episodes | The auto playlist `RDPN`. |
| Resume points | `playbackProgressPercentage` on each row. |

## Chapters and transcripts

- Chapters: YouTube derives them from timestamp lines in the description (`00:00 Intro`), which
  every row already carries. The `next` endpoint also lists them as macro markers.
- Transcripts: the web client reads captions through `get_transcript`. Not looked at yet.

## Fitting it into Sonora

Everything the Spotify work added is shared, so YouTube only fills the provider side:

1. `crates/youtube/src/podcasts.rs`: read a show page with its continuations, parse episode rows
   into `Track`s with `meta.episode`, `meta.description`, `meta.wide_cover`; the show as an
   `Album` with `ReleaseType::Podcast`; a show's about from its header.
2. `client.rs`: route `album`, `album_tracks` and `track` for `MPSP…` / `MPED…` ids; add the
   Podcasts filter to `search_albums`; add followed shows to `saved_albums` and saving to
   `set_album_saved`.
3. Features: `ShowPages` (description), `ResumePoints` (from `playbackProgressPercentage`),
   `Chapters` (from description timestamps). `PodcastCharts` only if YouTube has a podcast
   chart page; none was found yet.
4. Probe the signed-in rows (library, save toggle, progress) before relying on them.
