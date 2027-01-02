// A core for a plain browser: a small made-up library, drawn covers and a clock in place of a
// player. Nothing here is part of a build. `?empty` starts without an account and `?offline` fails.
import type { CoreEvent } from "../bridge";
import type { Album, ArtistCard, Item, Playback, Playlist, Queued, Track } from "../core";

const PROVIDER = "spotify:demo";
const query = new URLSearchParams(location.search);
const wait = (ms: number) => new Promise((done) => setTimeout(done, ms));
const svg = (body: string, size = "0 0 300 300") =>
  `data:image/svg+xml,${encodeURIComponent(`<svg xmlns="http://www.w3.org/2000/svg" width="600" height="600" viewBox="${size}">${body}</svg>`)}`;

/** A cover of a few shapes, whose colours and arrangement follow from `seed`. */
function cover(seed: number, hue = (seed * 67) % 360): string {
  const at = (n: number) => ((seed * 9301 + n * 49297) % 233280) / 233280;
  const fill = (n: number, light: number) => `hsl(${(hue + at(n) * 50) % 360} ${45 + at(n + 3) * 35}% ${light}%)`;
  const shapes = [
    `<circle cx="${60 + at(1) * 180}" cy="${60 + at(2) * 180}" r="${60 + at(3) * 70}" fill="${fill(4, 62)}"/><path d="M0 ${150 + at(5) * 90}Q150 ${90 + at(6) * 140} 300 ${170 + at(7) * 80}V300H0Z" fill="${fill(8, 22)}"/>`,
    [0, 1, 2, 3, 4].map((n) => `<rect x="${n * 60}" y="${at(n) * 200}" width="44" height="300" fill="${fill(n, 30 + n * 11)}"/>`).join(""),
    [5, 4, 3, 2, 1].map((n) => `<circle cx="150" cy="${150 + at(9) * 60}" r="${n * 34}" fill="${fill(n, 18 + n * 13)}"/>`).join(""),
  ];
  return svg(`<rect width="300" height="300" fill="${fill(0, 38)}"/>${shapes[seed % 3]}`);
}

/** A drawn bust in studio light, tall enough for a banner. */
const PORTRAIT = svg(`
  <defs><radialGradient id="a" cx=".3" cy=".25" r="1"><stop stop-color="#f4a86a"/><stop offset=".45" stop-color="#b3485a"/><stop offset="1" stop-color="#2a1238"/></radialGradient>
  <linearGradient id="b" x2="1"><stop stop-color="#ffd2a8"/><stop offset=".55" stop-color="#b86a5c"/><stop offset="1" stop-color="#4b2340"/></linearGradient>
  <linearGradient id="c" x2="1"><stop stop-color="#e6edf7"/><stop offset="1" stop-color="#3d3a63"/></linearGradient><filter id="s"><feGaussianBlur stdDeviation="3"/></filter></defs>
  <rect width="400" height="500" fill="url(#a)"/><circle cx="310" cy="110" r="70" fill="#ffdf9e" opacity=".35" filter="url(#s)"/>
  <path d="M40 500C50 380 130 350 200 345s150 35 160 155Z" fill="url(#c)"/><path d="M168 290h66v70q-33 26-66 0Z" fill="#8d4a4c"/>
  <ellipse cx="200" cy="215" rx="72" ry="94" fill="url(#b)"/><path d="M122 220C100 90 180 78 215 88c70 0 82 70 62 140-4-50-30-74-60-78-40 18-80 20-95 70Z" fill="#1d1024"/>`, "0 0 400 500");

const PEOPLE = ["Marlow Vane", "Ines Okafor", "The Paper Kites Club", "Halcyon Drift", "Juno Park", "Oskar Lind"];
const artists: ArtistCard[] = PEOPLE.map((name, n) => ({ provider: PROVIDER, id: `artist${n}`, name, cover: n === 3 ? null : n === 0 ? PORTRAIT : cover(n + 40) }));
const NAMES = ["Low Tide", "Glass Hours", "Night Garden", "Cardinal", "Somewhere Warmer", "Static & Gold", "Paper Moons", "Second Summer",
  "An Unreasonably Long Album Title That Keeps Going", "Afterimage", "Slow Weather", "Harbour"];
const albums: Album[] = NAMES.map((name, n) => ({
  provider: PROVIDER, id: `album${n}`, name, artists: PEOPLE[n % 6], artistRefs: [{ name: PEOPLE[n % 6], id: `artist${n % 6}` }],
  cover: cover(n + 1), kind: (["Album", "Single", "Ep"] as const)[n % 3], year: 2026 - (n % 5), trackCount: 10, explicit: false, rights: "℗ 2026 Demo Records",
}));
const WORDS = ["Undertow", "Paper Lanterns", "Blue Hour", "Softly, Then", "Meridian", "Runaway Kites", "Velvet Static", "Holding Pattern", "Sundial", "Last Train East"];
const songs: Track[] = albums.flatMap((album, a) => WORDS.map((word, n) => ({
  provider: PROVIDER, id: `song${a}-${n}`, name: a % 4 ? `${word}${n === 3 ? " (feat. Juno Park)" : ""}` : word, subtitle: "", artists: album.artists,
  artistRefs: album.artistRefs, album: album.name, albumId: album.id, cover: album.cover, durationMs: 150000 + ((a * 7 + n * 13) % 120) * 1000,
  explicit: (a + n) % 7 === 0, playable: !(a === 1 && n === 4), trackNumber: n + 1, discNumber: 1,
})));
const rights = { songs: true, order: true, edit: true, cover: true, coverOff: true, visibility: true };
const none = { songs: false, order: false, edit: false, cover: false, coverOff: false, visibility: false };
const playlists: Playlist[] = ["Late Drives", "Sunday Kitchen", "Focus, Mostly", "Gym (honest)", "New Indie", "Rainy Window"].map((name, n) => ({
  provider: PROVIDER, id: `playlist${n}`, name, owner: n < 4 ? "Robin" : "Demo Editors", ownerId: "me", owned: n < 4, cover: cover(n + 20), trackCount: n === 0 ? songs.length : 24, public: n > 3, rights: n < 4 ? rights : none,
}));
const lists = new Map<string, Track[]>();
const inPlaylist = (id: string) => lists.get(id) ?? (id === "playlist0" ? songs : songs.filter((_, n) => n % 5 === Number(id.slice(-1))));
const item = {
  album: (album: Album): Item => ({ Album: { album } }), artist: (artist: ArtistCard): Item => ({ Artist: { artist } }),
  playlist: (playlist: Playlist): Item => ({ Playlist: { playlist } }), track: (track: Track): Item => ({ Track: { track } }),
};
const choices = { sorts: [["Title", false], ["Artist", false], ["DateAdded", true], ["Length", true], ["Random", false]].map(([field, down]) => ({ field, descendsFirst: down, directed: field !== "Random" })),
  duration: null, years: null, tracks: null, hideExplicit: true, favorites: true, byYou: false };
const listed = <T>(rows: T[]) => ({ rows, headings: [], state: { total: rows.length, loading: false, catalog: false, choices } });
const find = (id: string) => songs.find((song) => song.id === id)!;

let tell: (event: CoreEvent) => void = () => {};
const liked = new Set(songs.filter((_, n) => n % 9 === 0).map((song) => song.id));
const now: Playback = {
  track: null, origin: null, status: "Idle", positionMs: 0, durationMs: 0, shuffle: false, repeat: "Off", hasNext: false, hasPrevious: false,
  autoplay: true, quality: null, lossless: false, sleep: null, skipped: [], tap: 0, device: null, away: null,
};
let past: Queued[] = [];
let coming: Queued[] = [];
let uids = 0;
const queued = (track: Track, reason: Queued["reason"] = "Context"): Queued => ({ uid: String(++uids), track, reason });
let since = performance.now();

function said(): Playback {
  Object.assign(now, { tap: now.tap + 1, hasNext: coming.length > 0, hasPrevious: past.length > 0, positionMs: at() });
  since = performance.now();
  const copy = structuredClone(now);
  tell({ kind: "playback", value: copy });
  tell({ kind: "queue", value: structuredClone({ past, current: now.track, upcoming: coming, source: now.origin }) });
  return copy;
}
let savedIn: { tree: string; name: string } | null = null;
const at = () => now.positionMs + (now.status === "Playing" ? performance.now() - since : 0);
function begin(track: Track) {
  Object.assign(now, { track, status: "Playing", positionMs: 0, durationMs: track.durationMs, quality: "FLAC 24-bit", lossless: true });
  since = performance.now();
  return said();
}
function step(way: 1 | -1) {
  const [from, to] = way > 0 ? [coming, past] : [past, coming];
  const next = way > 0 ? from.shift() : from.pop();
  if (!next) return said();
  if (now.track) way > 0 ? to.push(queued(now.track)) : to.unshift(queued(now.track));
  return begin(next.track);
}
function playFrom(tracks: Track[], index: number, origin: Playback["origin"]) {
  past = tracks.slice(0, index).map((track) => queued(track));
  coming = tracks.slice(index + 1).map((track) => queued(track));
  now.origin = origin;
  return begin(tracks[index]);
}
const LINES = ["Salt on the window, light on the floor", "You said it was nothing, I said it once more", "And the streetlamps were counting the cars going home",
  "We were louder than weather", "We were quieter than stone", "Hold on to the undertow", "It only takes you where you want to go", "Hold on, hold on", "", "Morning came in like a letter unsigned"];
const words = (text: string, from: number) => text.split(" ").filter(Boolean).map((word, n, all) => ({ text: `${word} `, startMs: from + (n * 3400) / all.length, endMs: from + ((n + 1) * 3400) / all.length }));
const tracksOf = (origin: { kind: string; id: string }) =>
  origin.kind === "Album" ? songs.filter((song) => song.albumId === origin.id) : origin.kind === "Artist" ? songs.filter((song) => song.artistRefs[0].id === origin.id) : inPlaylist(origin.id);
const preferences: any = {
  service: "Spotify", normalisation: true, gapless: true, sponsorblock: null, blockAi: false, keepsPlayed: true, scrobbles: null,
  stream: { kind: "spotify", service: "Spotify", converts: false, offers: [{ level: "Lossless", encoding: "FLAC" }, { level: "High", encoding: "Vorbis, 320 kbps" }, { level: "Normal", encoding: "Vorbis, 160 kbps" }, { level: "Low", encoding: "Vorbis, 96 kbps" }],
    wifi: { level: "Lossless", format: null, bitrate: null }, mobile: { level: "Normal", format: null, bitrate: null } },
  equalizer: { on: true, limiter: true, preset: "BassBoost", drawn: false, gains: [], bass: 4, treble: 1, response: Array.from({ length: 40 }, (_, n) => 6 * Math.exp(-n / 9) + Math.max(0, n - 30) / 8) },
  lyrics: { on: true, karaoke: true, blur: true, scrollPlain: false, romanized: false, romanizedFirst: false, systems: [], scale: 100, smaller: true, larger: true, wordedFirst: false, sources: [{ name: "a", title: "LRCLIB", on: true }, { name: "b", title: "NetEase", on: true }, { name: "c", title: "Genius", on: false }] },
  sessions: { official: true, address: "" },
};

/** What is downloaded or on its way, by its id. It comes in a little at a time. */
const here = new Map<string, { item: Item; state: "Waiting" | "Running" | "Done"; done: number; total: number; share: number }>();
const dealt = new Set<string>();
const idOf = (one: Item): string => (Object.values(Object.values(one)[0])[0] as { id: string }).id;
const moving = () => [...here.values()].filter((one) => one.state !== "Done");
const drop = (id: string) => { here.delete(id); tell({ kind: "downloads", value: null }); };
function stands(id: string): ["Waiting" | "Running" | "Done", number] | null {
  const alone = here.get(id);
  if (alone) return [alone.state, alone.share];
  for (const [of, one] of here) {
    const at = "Track" in one.item ? -1 : tracksOf({ kind: Object.keys(one.item)[0], id: of }).findIndex((song) => song.id === id);
    if (at < 0) continue;
    const part = one.share * one.total - at;
    return part >= 1 ? ["Done", 1] : part > 0 ? ["Running", part] : ["Waiting", 0];
  }
  return null;
}
function fetchOf(id: string, item: Item, total: number, share = 0) {
  here.set(id, { item, state: share >= 1 ? "Done" : "Waiting", done: Math.floor(share * total), total, share });
  tell({ kind: "downloads", value: null });
  const clock = setInterval(() => {
    const one = here.get(id);
    if (!one || one.state === "Done") return clearInterval(clock);
    one.state = "Running";
    one.share = Math.min(1, one.share + 0.4 / (total + 4));
    const done = Math.floor(one.share * total + 1e-6);
    const came = done !== one.done;
    one.done = done;
    if (one.share === 1) one.state = "Done";
    tell({ kind: came ? "downloads" : "downloadsProgress", value: null });
  }, 300);
}

type Args = Record<string, any>;
const answers: Record<string, (args: Args) => unknown> = {
  accounts: () => query.has("empty") ? [] : [
    { slug: PROVIDER, kind: query.get("kind") ?? "spotify", service: "Spotify", name: "Robin", avatar: cover(77), profile: "me", page: { provider: PROVIDER, id: "me", name: "Robin", cover: cover(77) }, authenticated: true, away: false, opening: false, catalog: true, downloads: true },
    { slug: "jellyfin:home", kind: "jellyfin", service: "Jellyfin", name: "Home server", avatar: null, profile: null, page: null, authenticated: true, away: false, opening: false, catalog: false, downloads: true }],
  kept_accounts: () => [{ slug: PROVIDER, kind: "spotify", service: "Spotify", label: "Robin", guest: false, connection: null, hasLibraries: false, identities: [] }],
  services: () => [["spotify", "Spotify"], ["youtube", "YouTube Music"], ["apple", "Apple Music"], ["tidal", "TIDAL"], ["deezer", "Deezer"], ["soundcloud", "SoundCloud"], ["jellyfin", "Jellyfin"], ["subsonic", "Subsonic"], ["plex", "Plex"]]
    .map(([kind, name]) => ({ slug: kind, kind, name, methods: ["jellyfin", "subsonic"].includes(kind) ? ["Credentials"] : kind === "youtube" ? ["Secret", "Anonymous"] : ["Default"], web: null, quickConnect: kind === "jellyfin", several: true })),
  abilities: () => ({ radio: true, editableLibrary: true, playlists: true, playlistCovers: true, playlistOrder: true, playlistVisibility: true, follows: true }),
  playback: () => structuredClone(now),
  saved_ids: () => ({ albums: albums.slice(0, 7).map((one) => one.id), artists: artists.slice(0, 4).map((one) => one.id), playlists }),
  liked_tracks: () => songs.filter((song) => liked.has(song.id)),
  set_track_liked: ({ id, liked: on }) => void (on ? liked.add(id) : liked.delete(id)),
  home: async ({ sink }) => {
    const feed = { quickPicks: [...playlists.slice(0, 4).map(item.playlist), ...albums.slice(0, 2).map(item.album), ...songs.slice(50, 66).map(item.track)], picking: false, shelves: [
      { title: "Made for you", items: playlists.map(item.playlist), more: null }, { title: "New this week", items: albums.slice(3, 11).map(item.album), more: "Releases" },
      { title: "Artists you come back to", items: artists.map(item.artist), more: null }, { title: "Songs to start with", items: songs.slice(20, 28).map(item.track), more: null }] };
    sink({ kind: "feed", value: feed });
  },
  genres: () => ["Indie", "Electronic", "Jazz", "Hip-Hop", "Ambient", "Classical", "Soul", "Folk"].map((name, n) => ({ provider: PROVIDER, id: name, name, cover: cover(n + 60) })),
  search: async ({ query, sink }) => {
    await wait(200);
    const has = (...texts: string[]) => texts.some((text) => text.toLowerCase().includes(query.toLowerCase()));
    const tracks = songs.filter((one) => has(one.name, one.artists)).slice(0, 30);
    const found = artists.filter((one) => has(one.name));
    sink({ kind: "results", value: { best: found[0] ? item.artist(found[0]) : null, tracks, albums: albums.filter((one) => has(one.name, one.artists)), artists: found, playlists: playlists.filter((one) => has(one.name)) } });
  },
  browse: ({ page }) => ({ name: page.Genre?.title ?? "Editors' Picks", featured: [], directory: false, shelves: [{ title: "Popular", items: playlists.map(item.playlist), more: null }, { title: "Fresh albums", items: albums.map(item.album), more: null }] }),
  release_feed: () => ({ groups: [{ period: "ThisWeek", releases: albums.slice(0, 4) }, { period: { Month: { year: 2026, month: 12 } }, releases: albums.slice(4, 10) }], supported: true, loading: false, any: true, answered: 6, followed: 6, more: true, incomplete: false }),
  recents: () => ({ plays: songs.slice(0, 50).map((track, n) => ({ track, at: Math.floor(Date.now() / 1000) - n * n * 420 })), more: false, everywhere: false }),
  library_songs: () => listed(songs.filter((song) => liked.has(song.id))), library_albums: () => listed(albums), library_artists: () => listed(artists),
  library_playlists: () => listed([{ Folder: { folder: { provider: PROVIDER, id: "f", name: "Road trips", playlists: 3, folders: 0, inside: [] } } }, ...playlists.map((playlist) => ({ Playlist: { playlist } }))]),
  folder_playlists: () => playlists.slice(0, 3).map((playlist) => ({ Playlist: { playlist } })),
  album: ({ id }) => ({ album: albums.find((one) => one.id === id), tracks: tracksOf({ kind: "Album", id }) }),
  album_more: () => ({ versions: [], alsoLike: albums.slice(5), similar: artists }),
  playlist: ({ id }) => ({ playlist: playlists.find((one) => one.id === id), tracks: inPlaylist(id) }),
  playlist_rows: ({ id }) => listed(inPlaylist(id)), playlist_tracks: ({ id }) => inPlaylist(id), playlist_holds: () => [],
  artist: ({ id }) => {
    const artist = artists.find((one) => one.id === id)!;
    return { ...artist, ...(query.has("faceless") && { cover: "/src/none.png" }), biography: `${artist.name} writes songs in a converted boathouse, mostly after midnight. The records move between tape loops, close harmony and drums that sound like they are in the next room.\n\nA new album follows this spring.`, monthlyListeners: 2481094, topTracks: tracksOf({ kind: "Artist", id }), albums: albums.filter((one) => one.artistRefs[0].id === id) };
  },
  artist_more: ({ id, sink }) => { const more = { topTracks: [], albums: [], appearsOn: albums.slice(2, 6), playlists: playlists.slice(3), similar: artists.filter((one) => one.id !== id), releases: {
    albums, lists: [{ kind: "All", seats: albums.map((_, n) => n), whole: true }, { kind: "Albums", seats: [0, 3, 6, 9], whole: true }, { kind: "Singles", seats: [1, 4], whole: false }], settled: 12, more: true } }; sink({ kind: "more", value: more }); return more; },
  grow_releases: () => ({ albums, lists: [{ kind: "All", seats: albums.map((_, n) => n), whole: true }, { kind: "Albums", seats: [0, 3, 6, 9], whole: true }, { kind: "Singles", seats: [1, 4, 7], whole: true }], settled: 12, more: false }),
  finish_artist_songs: () => wait(300), queue_now: () => null,
  artist_songs: ({ id }) => listed(tracksOf({ kind: "Artist", id })),
  song: ({ trackId }) => ({ track: find(trackId), cover: null, album: null, place: null, released: { year: 2026, month: 3, day: 14 }, plays: 1204311, kinds: ["Indie", "Dream pop"], label: "Demo Records", albumArtist: null, tempo: 118, languages: ["English"], isrc: null, copyright: "2026 Demo Records" }),
  song_people: () => ({ artist: null, credits: [{ roles: ["Composer", "Lyricist"], people: [{ name: PEOPLE[0], artistId: "artist0", cover: PORTRAIT }] }, { roles: ["Producer"], people: [{ name: PEOPLE[3], artistId: "artist3", cover: null }] }] }),
  song_listening: () => ({ plays: 14, lastPlayed: Math.floor(Date.now() / 1000) - 90000, likedAt: null }), similar_songs: () => songs.slice(30, 38),
  profile: () => ({ account: { provider: PROVIDER, id: "me", name: "Robin", cover: cover(77) }, own: true, handle: "robin", about: null, url: null, banner: null, followers: 48, following: 112, listed: false, followed: null, artistId: null, shelves: [{ title: "Playlists", items: playlists.map(item.playlist), more: null }] }),
  lyrics: async () => { await wait(300); return { Found: { others: [], lyrics: { source: "LRCLIB", link: null, submitter: null, writers: ["M. Vane"], synced: true,
    lines: Array.from({ length: 36 }, (_, n) => ({ startMs: n * 4000, endMs: null, text: LINES[n % LINES.length], words: words(LINES[n % LINES.length], n * 4000), under: null, backing: [], counter: false })) } } }; },
  preferences: () => structuredClone(preferences), lyrics_preferences: () => preferences.lyrics, tone_reach: () => 12,
  set_equalizer: ({ on }) => void (preferences.equalizer.on = on), play_preset: ({ preset }) => void (preferences.equalizer.preset = preset), set_gapless: ({ on }) => void (preferences.gapless = on),
  set_normalisation: ({ on }) => void (preferences.normalisation = on), set_stream: ({ network, ask }) => void (preferences.stream[network.toLowerCase()] = ask),
  scrobblers: () => [["lastfm", "Last.fm", "Approval"], ["listenbrainz", "ListenBrainz", "Token"], ["librefm", "Libre.fm", "Approval"]].map(([id, name, form], n) => ({ id, name, form, alternative: null, signup: null, linked: n === 0, on: true, account: n ? null : "robin", refused: false })),
  scrobbles: () => true, sonora_account: () => null, ask_sonora_code: () => "Done", enter_sonora_account: () => "WrongCode", device_rows: () => [{ id: null, name: "This phone", kind: "Phone", current: true, pending: false, reachable: true, note: null }, { id: 1, name: "Studio", kind: "Computer", current: false, pending: false, reachable: true, note: null }],
  download_settings: () => ({ wifiOnly: true, keepsPlayed: true, cacheGigabytes: 5 }), download_usage: () => ({ played: 1.3e9, downloads: 412e6 }), offers_downloads: () => true,
  downloads: ({ provider }) => provider !== PROVIDER ? null : structuredClone({
    collections: [...here.values()].filter((one) => one.state === "Done" && !("Track" in one.item)), songs: songs.filter((song) => stands(song.id)?.[0] === "Done") }),
  downloads_left: () => { const open = moving(); return open.length ? { songs: open.reduce((sum, one) => sum + one.total - one.done, 0), share: open.reduce((sum, one) => sum + one.share, 0) / open.length, seconds: 130, pause: null } : null; },
  track_downloads: ({ ids }) => ids.map(stands), track_download: ({ trackId }) => stands(trackId)?.[0] ?? null,
  collection_download: ({ id }) => structuredClone(here.get(id) ?? null),
  download_collection: ({ kind, id }) => fetchOf(id, kind === "Album" ? item.album(albums.find((one) => one.id === id)!) : item.playlist(playlists.find((one) => one.id === id)!), tracksOf({ kind, id }).length),
  download_tracks: ({ trackIds }) => { trackIds.forEach((id: string) => fetchOf(id, item.track(find(id)), 1)); return trackIds.length; },
  remove_downloaded_collection: ({ id }) => drop(id), remove_downloaded_tracks: ({ trackIds }) => trackIds.forEach(drop), cancel_downloads: () => moving().forEach((one) => drop(idOf(one.item))),
  suggest_songs: ({ held, count }) => { const found = songs.filter((song) => song.playable && !held.includes(song.id) && !dealt.has(song.id)).sort(() => Math.random() - 0.5).slice(0, count); found.forEach((song) => dealt.add(song.id)); return wait(500).then(() => found); },
  add_to_playlist: ({ id, trackIds }) => { lists.set(id, [...inPlaylist(id), ...trackIds.map(find)]); return wait(300); },
  remove_from_playlist: ({ id, trackIds }) => void lists.set(id, inPlaylist(id).filter((song) => !trackIds.includes(song.id))),
  arrange_playlist: ({ id, wanted }) => { lists.set(id, wanted.map(find)); return wait(400); },
  edit_playlist: ({ id, name }) => { const list = playlists.find((one) => one.id === id)!; if (name) list.name = name; return wait(300); },
  downloads_underway: ({ provider }) => ({ active: provider === PROVIDER ? moving().map((one) => structuredClone(one)) : [], left: null }),
  open_link: () => "Nowhere",
  share_ways: () => ({ page: "https://example.com", onRequest: false, universal: true }), share_link: () => "https://example.com/song",
  create_playlist: ({ name, trackIds }) => { const made = { ...playlists[1], id: `playlist${playlists.length}`, name, trackCount: trackIds.length, cover: null }; lists.set(made.id, trackIds.map(find)); playlists.unshift(made); return made; },
  queue_tracks: ({ trackIds, place }) => { const added = trackIds.map((id: string) => queued(find(id), "Asked")); place === "Next" ? coming.unshift(...added) : coming.push(...added); said(); return { count: 1, started: false }; },
  remove_queued: ({ uid }) => { coming = coming.filter((one) => one.uid !== uid); said(); }, clear_upcoming: () => { coming = []; said(); },
  move_upcoming: ({ from, gap }) => { const [moved] = coming.splice(from, 1); coming.splice(gap > from ? gap - 1 : gap, 0, moved); said(); },
  play: ({ trackIds, index, origin }) => playFrom(trackIds.map(find), index, origin),
  play_all: ({ trackIds, shuffled, origin }) => { now.shuffle = shuffled; return playFrom(trackIds.map(find), 0, origin); },
  play_collection: ({ origin, shuffled }) => { now.shuffle = shuffled; return playFrom(tracksOf(origin), 0, origin); },
  start_radio: ({ trackId }) => playFrom([find(trackId), ...songs.slice(50, 70)], 0, { kind: "Radio", id: trackId, name: find(trackId).name }),
  jump: ({ uid }) => { const to = coming.findIndex((one) => one.uid === uid); past.push(queued(now.track!), ...coming.slice(0, to)); const [next] = coming.splice(0, to + 1).slice(-1); return begin(next.track); },
  toggle_play: () => { const place = at(); now.positionMs = place; since = performance.now(); now.status = now.status === "Playing" ? "Paused" : "Playing"; return said(); },
  sign_in: ({ slug }) => ({ slug }),
  saving_folder: () => savedIn, pick_saving_folder: () => (savedIn = { tree: "tree", name: "Music/Sonora" }),
  save_songs: ({ job }) => {
    const all = { total: job.tracks.length, saved: 0, kept: 0, failed: 0, waiting: null };
    const standing = (through: number) => [{ ...job, tracks: undefined, total: all.total, through, failed: 0, share: through / all.total }];
    job.tracks.forEach((track: Track, at: number) => setTimeout(() => tell({ kind: "saves", value: { ...all, saved: at, name: track.name, jobs: standing(at) } }), at * 400));
    setTimeout(() => tell({ kind: "saves", value: { ...all, saved: all.total, name: null, jobs: standing(all.total) } }), all.total * 400);
    return all.total;
  },
  next: () => step(1), step_back: () => step(-1), previous: () => (at() > 3000 ? begin(now.track!) : step(-1)),
  seek: ({ positionMs }) => { now.positionMs = positionMs; since = performance.now(); said(); },
  set_shuffle: ({ on }) => { now.shuffle = on; return said(); }, set_repeat: ({ repeat }) => { now.repeat = repeat; return said(); }, set_autoplay: ({ on }) => { now.autoplay = on; return said(); },
  sleep_after: ({ minutes }) => { now.sleep = { At: { millis: Date.now() + minutes * 60000 } }; return said(); }, cancel_sleep: () => { now.sleep = null; return said(); },
  song_cover: ({ cover }) => cover, check_accounts: () => null,
};

/** What the core would answer. What is not made up here answers with nothing. */
export async function answer(name: string, args: Args): Promise<unknown> {
  await wait(name.startsWith("kept") || name === "accounts" ? 10 : 90);
  if (query.has("offline") && ["home", "album", "artist", "playlist"].includes(name)) throw "Offline";
  return answers[name]?.(args) ?? null;
}

export function start(heard: typeof tell) {
  tell = heard;
  fetchOf(albums[0].id, item.album(albums[0]), 10, 1);
  if (query.has("busy")) fetchOf(playlists[1].id, item.playlist(playlists[1]), 24, 0.4);
  if (!query.has("silent") && !query.has("empty")) setTimeout(() => void playFrom(songs.slice(0, 40), 3, { kind: "Playlist", id: "playlist0", name: "Late Drives" }), 300);
  setInterval(() => { if (now.status === "Playing" && at() >= now.durationMs) step(1); }, 500);
}
