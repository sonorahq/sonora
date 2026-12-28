# Local music documentation

## How does local music library work
1. Multiple folders can be added; the library is built from every folder's tracks together.
2. `Track` identity is the file system path. `Artist` is a normalized string, `Album` a normalized
   `(album_artist, name)` pair, or `(folder, name)` when the tags name no album artist.
3. Metadata fallback, in order: tag (`lofty`) -> `symphonia` -> filesystem hint -> raw filename.
   Symphonia skips an ID3v2 frame it cannot parse and keeps the rest, so it recovers tags with a
   malformed frame that `lofty` rejects whole.
4. Cover art: embedded picture -> `.jpg`/`.png` etc. in the folder nearby.
5. Artist portraits and banners: filesystem only, no tag equivalent. A scanned folder whose name
   normalizes to a resolved artist's name can hold a cover-like image (`artist.*`, `folder.*`,
   `cover.*`) for their portrait and a `banner.*` image (`.jpg`, `.jpeg`, `.png`, `.webp`) for
   their artist page banner. No match, no portrait (UI falls back to initials) or banner.
6. `album_artist` (the real grouping key for albums, not the per-track `artist`) follows the same
   cascade: tag `AlbumArtist` -> `symphonia`. With neither, the album is keyed by the track's
   folder (a `CD1`/`Disc 2` folder counts as the one above it), so tracks with different features
   still make one album. Such an album is credited to the artists every track shares after
   splitting on `,`, `;`, `feat.`, `ft.` and `featuring`, or `Various Artists`.
7. Scans are incremental. The index in `cache.sqlite` keeps every file's time, size and tags and
   every folder's time, and a scan goes as deep as it is asked to. A quick scan (startup, Sonora's
   own tag edits) lists a folder whose time has not moved from the index and opens none of its
   files. Update metadata lists every folder and stats every file, then reads the tags again of a
   file whose time or size moved. Rescan reads every file's tags again. Refresh on a library page
   is Update metadata when every folder is on a local disk and a quick scan when any is on network
   storage, since a stat per file costs a round trip on a share. Folders are merged *before*
   grouping, so an artist/album split across folders still merges into one entry.

## Playback

`wire::id3v2_end` skips a leading ID3v2 tag before handing the file to `rodio` — audio doesn't need
it, and it gives the Xing check the offset of the first MPEG frame. Used directly in
`playback::load`, and retried inside `probe_symphonia` so duration can still be recovered from the
audio frames even when the tag itself is unreadable.

## A lying Xing frame count (`wire::has_lying_xing_frame_count`)

Some mp3s carry a Xing/Info VBR header with a declared frame count of `0` instead of omitting it —
seen on files an old `ffmpeg`/`libavformat` (`Lavf54.20.4`) remuxed from a DASH/YouTube source,
which never goes back to patch the real count into a non-seekable pipe output. `symphonia` trusts
that count for gapless trimming: a declared `0` trims every packet in the track down to nothing, so
the file loads with no error and then plays silence end to end even though the MPEG frames that
follow decode fine, and every seek lands at the start. `wire::decodable_from` starts the decoder past
the header of that one frame, so it syncs to the next frame and never reads the count.

## A length nobody wrote down (`wire::counted_length`)

An mp3 without a Xing or VBRI header and a raw AAC file never say how long they are. `symphonia` then
guesses from the bitrate of the first frames and trims an mp3 to that guess, so a song that starts
louder than it goes on is cut off early. Playback counts the frames instead, which reads the whole
file once, and opens the decoder without the file's size so it has nothing to guess from. The scan
does not count, since it would read every such file on a network share in full.

## Local lyrics (`lyrics.rs`)

`LocalLyrics` is a `LyricsProvider` like the online services, listed as Local under Settings →
Playback → Lyrics providers. With it enabled it answers only for local tracks, from the first of
these that has lyrics:

1. A `Song.lrc` (or `Song.LRC`) beside `Song.flac`, read as UTF-8 with or without a BOM. It wins
   over the tags, since someone put it there for this track. A file that cannot be read or holds no
   timed line is logged and skipped, so the tags still get their turn.
2. An ID3v2 `SYLT` frame (MP3 only), with millisecond stamps. A frame typed as chords, events or
   trivia is skipped. A newline at either end of an entry breaks the line, so a frame timed by
   syllable keeps its words for karaoke.
3. The lyrics tag (`USLT`, Vorbis `LYRICS`, …): timed when it parses as LRC, plain text when it
   doesn't.

- It competes in the ranking with the other providers. Its trust wins most ties against a sheet of
  the same kind, never against a better kind (timed over plain, word by word over timed).
- Prefer local lyrics, shown only while Local is enabled, reads the file first and asks no service
  when it has lyrics.
- Never cached: `lyrics.json` holds only the services' sheets, so an edit to the tags or the `.lrc` shows on the next play.
  A local track whose services already answered rereads just the file.
- Lyrics for local files holds back only the online services. Local still answers, since the file
  never leaves the computer.
