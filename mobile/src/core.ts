// Written by mobile/scripts/core.py. Run it again instead of editing this file.

import { channel, invoke } from "./bridge";

export type ArtistSink = { kind: "more"; value: ArtistMore };
export type BrowseSink = { kind: "page"; value: BrowseDetail };
export type HomeSink = { kind: "feed"; value: HomeFeed } | { kind: "settled"; value: HomeFeed };
export type LinkPage = { kind: "approve"; value: string };
export type LyricsListener = { kind: "early"; value: LyricsAnswer };
export type ProfileSink = { kind: "profile"; value: ProfileDetail };
export type ReleaseListener = { kind: "changed"; value: null };
export type SearchSink = { kind: "results"; value: SearchResults };
export type SignInPrompts = { kind: "prompt"; value: SignInPrompt };

export interface Abilities {
  radio: boolean;
  editableLibrary: boolean;
  playlists: boolean;
  playlistCovers: boolean;
  playlistOrder: boolean;
  playlistVisibility: boolean;
  follows: boolean;
}

export interface Account {
  slug: string;
  kind: string;
  service: string;
  name: string;
  avatar: string | null;
  profile: string | null;
  page: AccountCard | null;
  authenticated: boolean;
  away: boolean;
  opening: boolean;
  catalog: boolean;
  downloads: boolean;
}

export interface AccountCard {
  provider: string;
  id: string;
  name: string;
  cover: string | null;
}

export interface AccountChoice {
  id: string;
  name: string;
  detail: string | null;
}

export type AccountKind =
  | "Session"
  | "Profile"
  | "Server"
  | "Library";

export interface Album {
  provider: string;
  id: string;
  name: string;
  artists: string;
  artistRefs: ArtistRef[];
  cover: string | null;
  kind: ReleaseKind;
  year: number;
  trackCount: number;
  explicit: boolean;
  rights: string | null;
}

export interface AlbumDetail {
  album: Album;
  tracks: Track[];
}

export interface AlbumList {
  rows: Album[];
  headings: string[];
  state: ListState;
}

export interface AlbumMore {
  versions: Album[];
  alsoLike: Album[];
  similar: ArtistCard[];
}

export interface Arrangement {
  sorting: Sorting | null;
  sieve: Sieve;
  seed: number;
}

export interface ArtistCard {
  provider: string;
  id: string;
  name: string;
  cover: string | null;
}

export interface ArtistDetail {
  provider: string;
  id: string;
  name: string;
  cover: string | null;
  biography: string | null;
  monthlyListeners: number | null;
  topTracks: Track[];
  albums: Album[];
}

export interface ArtistList {
  rows: ArtistCard[];
  headings: string[];
  state: ListState;
}

export interface ArtistMore {
  topTracks: Track[];
  albums: Album[];
  appearsOn: Album[];
  playlists: Playlist[];
  similar: ArtistCard[];
  releases: ReleasePage | null;
}

export interface ArtistRef {
  name: string;
  id: string | null;
}

export interface AwayDevice {
  id: number;
  name: string;
  kind: PlaybackDeviceKind;
  volume: number | null;
  lyrics: string | null;
  switchesAutoplay: boolean;
}

export interface BrowseDetail {
  name: string;
  featured: Featured[];
  shelves: Shelf[];
  directory: boolean;
}

export type BrowsePage =
  | { Genre: { id: string; title: string | null } }
  | "Picks"
  | { Shelf: { id: string } };

export interface Choices {
  sorts: SortChoice[];
  duration: Span | null;
  years: Span | null;
  tracks: Span | null;
  hideExplicit: boolean;
  favorites: boolean;
  byYou: boolean;
}

export interface CollectionDownload {
  state: DownloadState;
  done: number;
  total: number;
  share: number;
}

export type CollectionKind =
  | "Album"
  | "Playlist"
  | "Favorites";

export type CoreError =
  | "NotSignedIn"
  | "Offline"
  | "Busy"
  | "Blocked"
  | { SignIn: { problem: SignInProblem; message: string } }
  | { Failed: { message: string } };

export type CoverChange =
  | "Keep"
  | { Replace: { image: number[] } }
  | "Remove";

export interface CreditGroup {
  roles: string[];
  people: CreditedPerson[];
}

export interface CreditedPerson {
  name: string;
  artistId: string | null;
  cover: string | null;
}

export type DescriptionPart =
  | { Text: { text: string } }
  | { Link: { text: string; url: string } }
  | { Moment: { text: string; atMs: number } };

export type DeviceNote =
  | "Playing"
  | { SignedOut: { service: string } }
  | { OtherAccount: { service: string } }
  | "Fixed";

export interface DeviceRow {
  id: number | null;
  name: string;
  kind: PlaybackDeviceKind;
  current: boolean;
  pending: boolean;
  reachable: boolean;
  note: DeviceNote | null;
}

export type DiscographyKind =
  | "All"
  | "Singles"
  | "Albums"
  | "Eps";

export interface DiscographyList {
  kind: DiscographyKind;
  seats: number[];
  whole: boolean;
}

export interface DownloadList {
  collections: Downloaded[];
  songs: Track[];
}

export type DownloadPause =
  | "Offline"
  | "Metered"
  | { Resting: { seconds: number } };

export interface DownloadSettings {
  wifiOnly: boolean;
  keepsPlayed: boolean;
  cacheGigabytes: number;
}

export type DownloadState =
  | "Waiting"
  | "Running"
  | "Done"
  | "Failed";

export interface DownloadUsage {
  played: number;
  downloads: number;
}

export interface Downloaded {
  item: Item;
  state: DownloadState;
  done: number;
  total: number;
  share: number;
}

export interface DownloadsLeft {
  songs: number;
  share: number;
  seconds: number | null;
  pause: DownloadPause | null;
}

export interface DownloadsUnderway {
  active: Downloaded[];
  left: DownloadsLeft | null;
}

export interface EditedPlaylist {
  cover: string | null;
  coverOff: boolean;
}

export type EqualizerPreset =
  | "Flat"
  | "BassBoost"
  | "BassReducer"
  | "TrebleBoost"
  | "Vocal"
  | "Rock"
  | "Pop"
  | "Jazz"
  | "Classical"
  | "Electronic"
  | "Acoustic"
  | "Loudness";

export interface EqualizerSound {
  on: boolean;
  limiter: boolean;
  preset: EqualizerPreset | null;
  drawn: boolean;
  gains: number[];
  bass: number;
  treble: number;
  response: number[];
}

export interface Featured {
  badge: string;
  item: Item;
}

export interface Genre {
  provider: string;
  id: string;
  name: string;
  cover: string | null;
}

export type HistorySync =
  | "Syncing"
  | "Synced"
  | "Waiting";

export interface HomeFeed {
  quickPicks: Item[];
  picking: boolean;
  shelves: Shelf[];
}

export interface Identity {
  id: string;
  name: string;
  detail: string | null;
  active: boolean;
}

export type Item =
  | { Track: { track: Track } }
  | { Album: { album: Album } }
  | { Playlist: { playlist: Playlist } }
  | { Artist: { artist: ArtistCard } }
  | { Genre: { genre: Genre } }
  | { Station: { station: Station } }
  | { Account: { account: AccountCard } };

export type ItemKind =
  | "Track"
  | "Album"
  | "Artist"
  | "Playlist";

export interface KeptAccount {
  slug: string;
  kind: string;
  service: string;
  label: string | null;
  guest: boolean;
  connection: ServerConnection | null;
  hasLibraries: boolean;
  identities: Identity[];
}

export interface KeptAlbum {
  detail: AlbumDetail;
  more: AlbumMore | null;
}

export interface KeptArtist {
  detail: ArtistDetail;
  more: ArtistMore | null;
  releases: ReleasePage | null;
}

export interface KeptPlaylist {
  playlist: Playlist;
  songs: SongList | null;
}

export interface KeptSong {
  track: Track;
  detail: SongDetail | null;
  people: SongPeople | null;
  notes: SongNotes | null;
  audience: SongAudience | null;
  similar: Track[] | null;
}

export interface LibraryIds {
  tracks: string[];
  albums: string[];
}

export type LinkAnswer =
  | { Item: { item: Item } }
  | { SignIn: { service: string } }
  | "Nowhere"
  | "Bare";

export type LinkForm =
  | "Approval"
  | "Keys"
  | "Token"
  | "Server"
  | "Password";

export type LinkOutcome =
  | "Linked"
  | "KeyRefused"
  | "Offline"
  | "Failed"
  | "Cancelled";

export interface ListState {
  total: number;
  loading: boolean;
  catalog: boolean;
  choices: Choices;
}

export interface Lyrics {
  source: string;
  link: string | null;
  submitter: LyricsSubmitter | null;
  writers: string[];
  synced: boolean;
  lines: LyricsLine[];
}

export type LyricsAnswer =
  | { Found: { lyrics: Lyrics; others: Lyrics[] } }
  | "Instrumental"
  | "Missing";

export interface LyricsLane {
  startMs: number;
  endMs: number | null;
  text: string;
  words: LyricsWord[];
  under: LyricsText | null;
}

export interface LyricsLine {
  startMs: number;
  endMs: number | null;
  text: string;
  words: LyricsWord[];
  under: LyricsText | null;
  backing: LyricsLane[];
  counter: boolean;
}

export interface LyricsPreferences {
  on: boolean;
  karaoke: boolean;
  blur: boolean;
  scrollPlain: boolean;
  romanized: boolean;
  romanizedFirst: boolean;
  systems: RomanizedSystem[];
  scale: number;
  smaller: boolean;
  larger: boolean;
  sources: LyricsSource[];
  wordedFirst: boolean;
}

export interface LyricsSource {
  name: string;
  title: string;
  on: boolean;
}

export interface LyricsSubmitter {
  name: string;
  page: string;
}

export interface LyricsText {
  text: string;
  words: LyricsWord[];
}

export interface LyricsWord {
  startMs: number;
  endMs: number;
  text: string;
}

export type Novelty =
  | "Picks"
  | "Releases"
  | "Library";

export interface Origin {
  kind: OriginKind;
  id: string;
  name: string;
}

export type OriginKind =
  | "Album"
  | "Playlist"
  | "Artist"
  | "Library"
  | "Search"
  | "Home"
  | "Radio"
  | "Station";

export interface PeoplePage {
  people: Item[];
  more: boolean;
}

export interface Person {
  id: string;
  name: string;
  avatar: string | null;
  profileId: string | null;
}

export interface PlayLog {
  plays: Played[];
  more: boolean;
  everywhere: boolean;
}

export interface Playback {
  track: Track | null;
  origin: Origin | null;
  status: Status;
  positionMs: number;
  durationMs: number;
  shuffle: boolean;
  repeat: Repeat;
  hasNext: boolean;
  hasPrevious: boolean;
  autoplay: boolean;
  quality: string | null;
  lossless: boolean;
  sleep: SleepTimer | null;
  skipped: SkippedPart[];
  tap: number;
  device: PlaybackDevice | null;
  away: AwayDevice | null;
}

export interface PlaybackDevice {
  id: string;
  name: string;
  kind: PlaybackDeviceKind;
}

export type PlaybackDeviceKind =
  | "Computer"
  | "Phone"
  | "Tablet"
  | "Speaker"
  | "Tv"
  | "Other";

export interface Played {
  track: Track;
  at: number | null;
}

export type PlayerNotice =
  | "SleepEnded"
  | { QueueRemoved: { undo: number; count: number; name: string } }
  | { QueueCleared: { undo: number } }
  | { KeyRefused: { service: string } };

export interface Playlist {
  provider: string;
  id: string;
  name: string;
  owner: string;
  ownerId: string | null;
  owned: boolean;
  cover: string | null;
  trackCount: number;
  public: boolean;
  rights: PlaylistRights;
}

export interface PlaylistDetail {
  playlist: Playlist;
  tracks: Track[];
}

export type PlaylistError =
  | "Running"
  | "SignedOut"
  | "Offline"
  | "PictureTooLarge"
  | "NotAPicture"
  | { Failed: { message: string } };

export interface PlaylistFolder {
  provider: string;
  id: string;
  name: string;
  playlists: number;
  folders: number;
  inside: string[];
}

export interface PlaylistList {
  rows: PlaylistRow[];
  state: ListState;
}

export interface PlaylistRights {
  songs: boolean;
  order: boolean;
  edit: boolean;
  cover: boolean;
  coverOff: boolean;
  visibility: boolean;
}

export type PlaylistRow =
  | { Folder: { folder: PlaylistFolder } }
  | { Playlist: { playlist: Playlist } };

export interface Preferences {
  service: string | null;
  normalisation: boolean | null;
  gapless: boolean | null;
  sponsorblock: boolean | null;
  blockAi: boolean | null;
  stream: StreamChoice | null;
  equalizer: EqualizerSound | null;
  keepsPlayed: boolean;
  scrobbles: boolean | null;
  lyrics: LyricsPreferences;
  sessions: SessionServer;
}

export type Problem =
  | "Unavailable"
  | "TimedOut"
  | "Throttled"
  | "Refused"
  | "Denied"
  | { DeviceLost: { device: string } }
  | "Gated"
  | { Unsubscribed: { upgrade: string } }
  | "Blocked"
  | "Offline"
  | { Stopped: { timedOut: boolean } }
  | { NoRadio: { name: string } }
  | { Failed: { message: string } };

export type ProfileCircle =
  | "Followers"
  | "Following";

export interface ProfileDetail {
  account: AccountCard;
  own: boolean;
  handle: string | null;
  about: string | null;
  url: string | null;
  banner: string | null;
  followers: number | null;
  following: number | null;
  listed: boolean;
  followed: boolean | null;
  artistId: string | null;
  shelves: Shelf[];
}

export interface Queue {
  past: Queued[];
  current: Track | null;
  upcoming: Queued[];
  source: Origin | null;
}

export interface QueueAnswer {
  count: number;
  started: boolean;
}

export type QueuePlace =
  | "Next"
  | "End"
  | "Last";

export interface Queued {
  uid: string;
  track: Track;
  reason: QueuedAs;
}

export type QueuedAs =
  | "Asked"
  | "Context"
  | "Similar";

export interface ReleaseFeed {
  groups: ReleaseGroup[];
  supported: boolean;
  loading: boolean;
  any: boolean;
  answered: number;
  followed: number;
  more: boolean;
  incomplete: boolean;
}

export type ReleaseFilter =
  | "Albums"
  | "Singles"
  | "Compilations"
  | "AppearsOn";

export interface ReleaseGroup {
  period: ReleasePeriod;
  releases: Album[];
}

export type ReleaseKind =
  | "Album"
  | "Single"
  | "Compilation"
  | "Ep"
  | "Audiobook"
  | "Podcast";

export interface ReleasePage {
  albums: Album[];
  lists: DiscographyList[];
  settled: number;
  more: boolean;
}

export type ReleasePeriod =
  | "ThisWeek"
  | "LastWeek"
  | { Month: { year: number; month: number } };

export type ReleaseStep =
  | "Open"
  | "Refresh"
  | "Older"
  | "Retry"
  | "Appearances";

export type Repeat =
  | "Off"
  | "All"
  | "One";

export interface RomanizedSystem {
  system: WritingSystem;
  on: boolean;
}

export interface SavedIds {
  albums: string[] | null;
  playlists: Playlist[] | null;
  artists: string[] | null;
}

export type SavedKind =
  | "Album"
  | "Playlist"
  | "Artist";

export interface Scrobbler {
  id: string;
  name: string;
  form: LinkForm;
  alternative: LinkForm | null;
  signup: string | null;
  linked: boolean;
  on: boolean;
  account: string | null;
  refused: boolean;
}

export interface SearchResults {
  best: Item | null;
  tracks: Track[];
  albums: Album[];
  artists: ArtistCard[];
  playlists: Playlist[];
}

export interface ServerConnection {
  server: string;
  username: string;
  name: string | null;
}

export interface ServerLibraries {
  all: ServerLibrary[];
  several: boolean;
}

export interface ServerLibrary {
  id: number;
  name: string | null;
  chosen: boolean;
  missing: boolean;
}

export interface Service {
  slug: string;
  kind: string;
  name: string;
  methods: SignInMethod[];
  web: WebSignIn | null;
  quickConnect: boolean;
  several: boolean;
}

export interface SessionMember {
  id: string;
  name: string;
  image: string | null;
  host: boolean;
  you: boolean;
  service: string | null;
  kind: string | null;
}

export type SessionNotice =
  | "StartNeedsAccount"
  | "JoinNeedsAccount"
  | "NotFound"
  | { NeedsService: { service: string } }
  | "Unsupported"
  | "Full"
  | "TooManyTries"
  | "TooManySessions"
  | "Unreachable"
  | "Failed"
  | "Lost"
  | "Ended"
  | "Left"
  | "Removed"
  | { SongMissing: { song: string } }
  | { SongNotLooked: { song: string } }
  | { SongClean: { song: string } }
  | { SongFailed: { song: string } };

export interface SessionServer {
  official: boolean;
  address: string;
}

export type SessionServerAnswer =
  | "Saved"
  | "Empty"
  | "Malformed"
  | "Silent";

export interface SessionWait {
  song: string;
  looking: boolean;
}

export interface ShareWays {
  page: string | null;
  onRequest: boolean;
  universal: boolean;
}

export interface SharedSession {
  code: string;
  service: string;
  anyService: boolean;
  hosting: boolean;
  reconnecting: boolean;
  members: SessionMember[];
  wait: SessionWait | null;
}

export interface Shelf {
  title: string;
  items: Item[];
  more: ShelfLink | null;
}

export type ShelfLink =
  | "Releases"
  | "Picks"
  | "Recents"
  | { Shelf: { id: string } };

export interface Sieve {
  duration: Span | null;
  years: Span | null;
  tracks: Span | null;
  hideExplicit: boolean;
  favorites: boolean;
  byYou: boolean;
}

export type SignInMethod =
  | "Default"
  | "Anonymous"
  | "Secret"
  | "Credentials";

export type SignInProblem =
  | "Premium"
  | "Subscription"
  | "Region"
  | "Credentials"
  | "Password"
  | "Network"
  | "Blocked"
  | "Cancelled"
  | "Refused";

export type SignInPrompt =
  | { Accounts: { kind: AccountKind; choices: AccountChoice[] } }
  | { Code: { code: string; url: string } }
  | { Url: { url: string } }
  | { Window: { url: string } }
  | "Secret";

export type SignInRequest =
  | "Default"
  | "Anonymous"
  | "Secret"
  | { Credentials: { server: string; username: string; password: string; name: string | null } };

export interface SkippedPart {
  startMs: number;
  endMs: number;
}

export type SleepTimer =
  | { At: { millis: number } }
  | "EndOfTrack";

export interface SongArtist {
  id: string | null;
  name: string;
  cover: string | null;
  biography: string | null;
}

export interface SongAudience {
  topFans: SongFan[];
  firstFans: SongFan[];
  firstDays: number;
  likers: Person[];
}

export interface SongCounts {
  likes: number | null;
  reposts: number | null;
  comments: number | null;
  commentsClosed: boolean;
}

export interface SongCredit {
  name: string;
  role: string;
}

export interface SongDate {
  year: number;
  month: number | null;
  day: number | null;
}

export interface SongDetail {
  track: Track;
  cover: string | null;
  album: Album | null;
  place: SongPlace | null;
  released: SongDate | null;
  plays: number | null;
  kinds: string[];
  label: string | null;
  albumArtist: string | null;
  tempo: number | null;
  languages: string[];
  isrc: string | null;
  copyright: string | null;
}

export interface SongFan {
  person: Person;
  plays: number;
  verified: boolean;
}

export interface SongFeatures {
  comments: boolean;
  commentLikes: boolean;
  commentWriting: boolean;
  reposts: boolean;
  waveform: boolean;
  similar: boolean;
  plays: boolean;
  titleOpensSong: boolean;
}

export interface SongList {
  rows: Track[];
  headings: string[];
  state: ListState;
}

export interface SongListening {
  plays: number;
  lastPlayed: number | null;
  likedAt: number | null;
}

export interface SongNotes {
  counts: SongCounts;
  description: DescriptionPart[];
  label: string | null;
}

export interface SongPeople {
  credits: CreditGroup[];
  artist: SongArtist | null;
}

export interface SongPlace {
  tracks: Track[];
  at: number;
  shownFrom: number;
  shownTo: number;
}

export interface SonoraAccount {
  name: string;
  email: string;
  page: string;
  sync: HistorySync;
  remote: boolean;
}

export type SonoraEntry =
  | "Done"
  | "BadEmail"
  | "BadServer"
  | "Closed"
  | "WrongCode"
  | "Busy"
  | "Unreachable";

export interface SortChoice {
  field: SortField;
  descendsFirst: boolean;
  directed: boolean;
}

export type SortField =
  | "Title"
  | "Artist"
  | "Album"
  | "Genre"
  | "DateAdded"
  | "DateLiked"
  | "AddedBy"
  | "Length"
  | "Name"
  | "Owner"
  | "Year"
  | "Modified"
  | "Tracks"
  | "Random";

export interface Sorting {
  field: SortField;
  descending: boolean;
}

export interface Span {
  low: number;
  high: number;
}

export interface Station {
  provider: string;
  id: string;
  name: string;
  cover: string | null;
}

export type Status =
  | "Idle"
  | "Loading"
  | "Playing"
  | "Paused";

export interface StreamAsk {
  level: StreamLevel;
  format: StreamFormat | null;
  bitrate: number | null;
}

export interface StreamChoice {
  kind: string;
  service: string;
  offers: StreamOffer[];
  converts: boolean;
  wifi: StreamAsk;
  mobile: StreamAsk;
}

export type StreamFormat =
  | "Mp3"
  | "Opus"
  | "Aac";

export type StreamLevel =
  | "HiRes"
  | "Lossless"
  | "High"
  | "Normal"
  | "Low";

export type StreamNetwork =
  | "Wifi"
  | "Mobile";

export interface StreamOffer {
  level: StreamLevel;
  encoding: string;
}

export type Together =
  | "Apart"
  | "Joining"
  | { Here: { session: SharedSession } };

export interface Track {
  provider: string;
  id: string;
  name: string;
  subtitle: string;
  artists: string;
  artistRefs: ArtistRef[];
  album: string;
  albumId: string | null;
  cover: string | null;
  durationMs: number;
  explicit: boolean;
  playable: boolean;
  trackNumber: number;
  discNumber: number;
}

export interface WebSignIn {
  url: string;
  landing: string;
  domain: string;
  proof: string[];
  agent: string | null;
  style: string | null;
}

export type WritingSystem =
  | "Japanese"
  | "Chinese"
  | "Korean"
  | "Cyrillic"
  | "Greek"
  | "Arabic"
  | "Other";

export const core = {
  /** What the account signed in to `provider` can do. Nothing when there is none. */
  abilities: (provider: string) =>
    invoke<Abilities>("abilities", { provider }),
  /** The accounts signed in right now. Right after the start that is every kept one, marked as opening until its `restore` has returned. */
  accounts: () =>
    invoke<Account[]>("accounts"),
  addToPlaylist: (provider: string, id: string, trackIds: string[]) =>
    invoke<void>("add_to_playlist", { provider, id, trackIds }),
  album: (provider: string, id: string) =>
    invoke<AlbumDetail>("album", { provider, id }),
  /** What goes under an album's songs. `artist_id` is the album's artist where it names one. */
  albumMore: (provider: string, id: string, artistId: string | null) =>
    invoke<AlbumMore>("album_more", { provider, id, artistId }),
  /** The ids of an album's songs, for adding the whole of it to a playlist. */
  albumTrackIds: (provider: string, id: string) =>
    invoke<string[]>("album_track_ids", { provider, id }),
  /** Answers the prompt the sign-in of `slug` waits on. */
  answerSignIn: (slug: string, input: string) =>
    invoke<void>("answer_sign_in", { slug, input }),
  /** Saves an edited list of songs: takes out `removed` and puts the rest in the order `wanted`. `seen` is the whole playlist as it stood before the edit. */
  arrangePlaylist: (provider: string, id: string, seen: string[], removed: string[], wanted: string[]) =>
    invoke<void>("arrange_playlist", { provider, id, seen, removed, wanted }),
  artist: (provider: string, id: string) =>
    invoke<ArtistDetail>("artist", { provider, id }),
  /** The whole discography of an artist and who is like them. The providers name similar artists on an album, so `album_id`, one of the artist's own, is what they are asked by. The releases as the page lists them come through `sink` alone, always once. */
  artistMore: (provider: string, id: string, known: string[], albumId: string | null, sink: (told: ArtistSink) => void) =>
    invoke<ArtistMore>("artist_more", { provider, id, known, albumId, sink: channel(sink) }),
  /** Reads the next releases of an artist whose service hands them out a page at a time in among the others. `first` starts from the top, where the ones read a short while ago are at hand. The answer is empty where the service hands out nothing by the page. */
  artistReleases: (provider: string, id: string, first: boolean) =>
    invoke<ReleasePage>("artist_releases", { provider, id, first }),
  /** The songs of an artist, sorted and filtered, newest release first when no order is chosen. The list is empty and `loading` until `finish_artist_songs` is through, since songs that came in one by one would push the rest around. A list narrowed down to the listener's favorites has those from the start. */
  artistSongs: (provider: string, id: string, wanted: Arrangement) =>
    invoke<SongList>("artist_songs", { provider, id, wanted }),
  /** Has the server mail a code to `email`. An empty `server` means the official one. */
  askSonoraCode: (server: string, email: string) =>
    invoke<SonoraEntry>("ask_sonora_code", { server, email }),
  /** Reads a page of shelves anew. What is ready before the rest lands in `sink`. */
  browse: (provider: string, page: BrowsePage, sink: (told: BrowseSink) => void) =>
    invoke<BrowseDetail>("browse", { provider, page, sink: channel(sink) }),
  /** Cancels everything of `provider` that is on its way and answers how many songs that were. */
  cancelDownloads: (provider: string) =>
    invoke<number>("cancel_downloads", { provider }),
  /** Gives up the link under way, which then ends as cancelled. */
  cancelLink: () =>
    invoke<void>("cancel_link"),
  /** Gives up the sign-in of `slug` that is under way, which then fails as cancelled. */
  cancelSignIn: (slug: string) =>
    invoke<void>("cancel_sign_in", { slug }),
  cancelSleep: () =>
    invoke<Playback>("cancel_sleep"),
  /** Asks at once for every account that is not there, as when the app comes to the front. */
  checkAccounts: () =>
    invoke<void>("check_accounts"),
  /** Moves playback to the device `id`, or to this phone without one, with its whole queue. The player shows the other device and controls it once the music arrived there. Answers what the player shows now. */
  chooseDevice: (id: number | null) =>
    invoke<Playback>("choose_device", { id }),
  /** Makes the account `slug` act as another of its `identities`. Everything read from it before is out of date afterwards. */
  chooseIdentity: (slug: string, id: string) =>
    invoke<Account | null>("choose_identity", { slug, id }),
  /** Limits the account `slug` to some libraries of its server, or to none of them in particular when `ids` is empty. Everything read from it before is out of date afterwards. */
  chooseLibraries: (slug: string, ids: number[]) =>
    invoke<Account | null>("choose_libraries", { slug, ids }),
  /** Removes every play of the account from this device. With a Sonora account it removes everything the listener played, on every device and account. */
  clearHistory: (provider: string) =>
    invoke<void>("clear_history", { provider }),
  /** Removes the played songs. The downloads stay. */
  clearPlayed: () =>
    invoke<void>("clear_played"),
  clearUpcoming: () =>
    invoke<void>("clear_upcoming"),
  /** Where a collection stands that was downloaded as a whole, or nothing when it was not. */
  collectionDownload: (provider: string, kind: CollectionKind, id: string) =>
    invoke<CollectionDownload | null>("collection_download", { provider, kind, id }),
  /** A larger picture of a cover the core handed out, worked out from its address alone. Answers the cover itself when the provider cannot do that. */
  coverLarge: (provider: string, cover: string) =>
    invoke<string>("cover_large", { provider, cover }),
  /** Makes a playlist with `track_ids` in it. */
  createPlaylist: (provider: string, name: string, trackIds: string[]) =>
    invoke<Playlist>("create_playlist", { provider, name, trackIds }),
  deletePlaylist: (provider: string, id: string) =>
    invoke<void>("delete_playlist", { provider, id }),
  /** The places the music can play at, this phone first. Empty while no other Sonora app of the listener is connected and while Sonora Remote is off. [`SonoraAccountWatcher::elsewhere`] tells when it changed. */
  deviceRows: () =>
    invoke<DeviceRow[]>("device_rows"),
  /** Downloads a whole collection. Returns once its songs are listed, not when they are there. Songs that join a playlist or the favorites later are downloaded too. */
  downloadCollection: (provider: string, kind: CollectionKind, id: string) =>
    invoke<void>("download_collection", { provider, kind, id }),
  downloadSettings: () =>
    invoke<DownloadSettings>("download_settings"),
  /** Downloads songs the core handed out. Answers how many of them can be. */
  downloadTracks: (provider: string, trackIds: string[]) =>
    invoke<number>("download_tracks", { provider, trackIds }),
  /** What the played songs and the downloads take, counted on the disk. */
  downloadUsage: () =>
    invoke<DownloadUsage>("download_usage"),
  /** What was downloaded from `provider`. */
  downloads: (provider: string) =>
    invoke<DownloadList>("downloads", { provider }),
  /** How much of everything on its way has arrived over all accounts, with the number of songs left, or nothing when none is. */
  downloadsLeft: () =>
    invoke<DownloadsLeft | null>("downloads_left"),
  /** What is on its way from `provider`, which is short enough to read as often as it changes. */
  downloadsUnderway: (provider: string) =>
    invoke<DownloadsUnderway>("downloads_underway", { provider }),
  /** Takes the gains of a curve drawn by hand, one for each band. Those of a finger that still moves are heard at once and kept when it lifts, with `settled`. */
  drawCurve: (gains: number[], settled: boolean) =>
    invoke<void>("draw_curve", { gains, settled }),
  /** Renames a playlist, changes its cover or both. A `name` left out stays as it is. */
  editPlaylist: (provider: string, id: string, name: string | null, cover: CoverChange) =>
    invoke<EditedPlaylist | null>("edit_playlist", { provider, id, name, cover }),
  /** Signs the phone in with the code mailed to `email`. `device` is what the listener knows this phone by in the list of their devices. */
  enterSonoraAccount: (server: string, email: string, code: string, device: string) =>
    invoke<SonoraEntry>("enter_sonora_account", { server, email, code, device }),
  /** The favorite songs, which a streaming service's library is made of and a catalog holds beside its own. */
  favoriteSongs: (provider: string, wanted: Arrangement) =>
    invoke<SongList>("favorite_songs", { provider, wanted }),
  /** The positions of the songs an in-page search finds among `ids`, by name, artist or album. */
  findSongs: (provider: string, ids: string[], query: string) =>
    invoke<number[]>("find_songs", { provider, ids, query }),
  /** Reads every song of an artist, which `artist_songs` then has at hand for a while. Some services take a request for each album. */
  finishArtistSongs: (provider: string, id: string) =>
    invoke<void>("finish_artist_songs", { provider, id }),
  /** Reads the rest of a long playlist and returns once its last song is in. One that failed on the way goes on from there when it is asked again. */
  finishPlaylist: (provider: string, id: string) =>
    invoke<void>("finish_playlist", { provider, id }),
  /** What sits directly in a folder of playlists, folders first. Nothing when the folder is no longer in the library. */
  folderPlaylists: (provider: string, id: string) =>
    invoke<PlaylistRow[] | null>("folder_playlists", { provider, id }),
  /** Says whether the app is in front. While it is, while it plays and for a while after that, the Sonora account tells at once what other devices do. Changes made here always go out by themselves. */
  followSonoraAccount: (front: boolean) =>
    invoke<void>("follow_sonora_account", { front }),
  /** The genres of a service, or none where it lists none. A genre whose page turned out empty is left out. */
  genres: (provider: string) =>
    invoke<Genre[]>("genres", { provider }),
  /** Reads on until the list `kind` of an artist's releases shows more than before or is whole. It reads the songs of a release, which tell whether a single came out ahead of it, or the next page where the service hands singles out that way. */
  growReleases: (provider: string, id: string, kind: DiscographyKind) =>
    invoke<ReleasePage>("grow_releases", { provider, id, kind }),
  /** Reads the home page of `provider` into `sink` and returns once the provider has answered. What takes longer, such as another try after nothing came, lands in the sink later. It fails only when there is nothing to show. */
  home: (provider: string, sink: (told: HomeSink) => void) =>
    invoke<void>("home", { provider, sink: channel(sink) }),
  /** Whether the listener reposted a song, or nothing until `read_reposted` was answered. */
  isReposted: (provider: string, trackId: string) =>
    invoke<boolean | null>("is_reposted", { provider, trackId }),
  /** Joins the session a six-digit code names, leaving the one the listener is in. */
  joinSession: (code: string) =>
    invoke<void>("join_session", { code }),
  /** Plays the song `uid` of the queue page now, whether it is still to come or already played. */
  jump: (uid: string) =>
    invoke<Playback>("jump", { uid }),
  /** Every sign-in kept on the phone, which `restore` opens. */
  keptAccounts: () =>
    invoke<KeptAccount[]>("kept_accounts"),
  /** An album's page that was read a short while ago, or nothing. It asks nobody, so a page can call it before it draws. */
  keptAlbum: (provider: string, id: string) =>
    invoke<KeptAlbum | null>("kept_album", { provider, id }),
  /** An artist's page that was read a short while ago, or nothing. It asks nobody, so a page can call it before it draws. */
  keptArtist: (provider: string, id: string) =>
    invoke<KeptArtist | null>("kept_artist", { provider, id }),
  /** A page of shelves that was read a short while ago, or nothing. It asks nobody, so a page can call it before it draws. */
  keptBrowse: (provider: string, page: BrowsePage) =>
    invoke<BrowseDetail | null>("kept_browse", { provider, page }),
  /** A playlist whose page was opened before, or nothing. It asks nobody, so a page can call it before it draws. `renew_playlist` brings it up to date behind that. */
  keptPlaylist: (provider: string, id: string, wanted: Arrangement) =>
    invoke<KeptPlaylist | null>("kept_playlist", { provider, id, wanted }),
  /** The page of an account that was read a short while ago, or nothing. It asks nobody, so a page can call it before it draws. */
  keptProfile: (provider: string, id: string) =>
    invoke<ProfileDetail | null>("kept_profile", { provider, id }),
  /** The people around an account as far as they were read a short while ago, or nothing. It asks nobody, so a page can call it before it draws. */
  keptProfilePeople: (provider: string, id: string, circle: ProfileCircle) =>
    invoke<PeoplePage | null>("kept_profile_people", { provider, id, circle }),
  /** The songs played in Sonora, newest first. */
  keptRecents: (provider: string) =>
    invoke<PlayLog>("kept_recents", { provider }),
  /** What is known of a song's page without asking anybody, so a page can call it before it draws. A song that stood in any list has at least its `track`. */
  keptSong: (provider: string, trackId: string) =>
    invoke<KeptSong | null>("kept_song", { provider, trackId }),
  /** `song_waveform` for a song whose waveform was read a short while ago, or nothing. It asks nobody, so a view can call it whenever its width changes. */
  keptWaveform: (provider: string, trackId: string, bars: number) =>
    invoke<number[] | null>("kept_waveform", { provider, trackId, bars }),
  /** Whether `text` is a link to somewhere other than `provider`, which a search of that account cannot answer. */
  leadsElsewhere: (provider: string, text: string) =>
    invoke<boolean>("leads_elsewhere", { provider, text }),
  /** Leaves the session, or gives up a start or a join. A host ends it for everyone. */
  leaveSession: () =>
    invoke<void>("leave_session"),
  /** Signs the phone out of the Sonora account. */
  leaveSonoraAccount: () =>
    invoke<void>("leave_sonora_account"),
  libraryAlbums: (provider: string, wanted: Arrangement) =>
    invoke<AlbumList>("library_albums", { provider, wanted }),
  libraryArtists: (provider: string, wanted: Arrangement) =>
    invoke<ArtistList>("library_artists", { provider, wanted }),
  /** The songs and albums in the library of a provider that keeps it apart from the favorites. */
  libraryIds: (provider: string) =>
    invoke<LibraryIds>("library_ids", { provider }),
  /** The top level of the playlists: the folders and the playlists that sit in none. */
  libraryPlaylists: (provider: string, wanted: Arrangement) =>
    invoke<PlaylistList>("library_playlists", { provider, wanted }),
  /** The songs of the library as far as they are in: every song of a catalog such as a server of the listener's own, and the liked ones of a streaming service. It fails only when there is nothing to show and the load failed. */
  librarySongs: (provider: string, wanted: Arrangement) =>
    invoke<SongList>("library_songs", { provider, wanted }),
  /** The liked songs, whose ids a heart on a row checks. They are what the last launch kept, or with `fresh` what the provider says now, which takes as long as its list does. */
  likedTracks: (provider: string, fresh: boolean) =>
    invoke<Track[]>("liked_tracks", { provider, fresh }),
  /** Links a scrobbling service with the two fields of `form`, which is one the service offers, and switches it on. One that is approved on a page asks for it through `page` and waits up to five minutes. */
  linkScrobbler: (id: string, form: LinkForm, first: string, second: string, page: (told: LinkPage) => void) =>
    invoke<LinkOutcome>("link_scrobbler", { id, form, first, second, page: channel(page) }),
  /** Looks up the lyrics of a track the core handed out. `early` hears of a timed sheet that is there while better ones may still come. The answer holds every source's. */
  lyrics: (provider: string, trackId: string, early: (told: LyricsListener) => void) =>
    invoke<LyricsAnswer>("lyrics", { provider, trackId, early: channel(early) }),
  /** Looks up the lyrics of the song that comes next, so that they are there when it starts. */
  lyricsAhead: () =>
    invoke<void>("lyrics_ahead"),
  /** The part of [`Self::preferences`] the lyrics view follows. */
  lyricsPreferences: () =>
    invoke<LyricsPreferences>("lyrics_preferences"),
  /** Moves a lyrics source that is on to the gap before the one at `gap` of those that are on. */
  moveLyricsSource: (name: string, gap: number) =>
    invoke<void>("move_lyrics_source", { name, gap }),
  /** Moves the upcoming song at `from` to the gap before the one at `gap`, as a drag does. */
  moveUpcoming: (from: number, gap: number) =>
    invoke<void>("move_upcoming", { from, gap }),
  next: () =>
    invoke<Playback>("next"),
  /** Tells what the page of new music can be made of. A guest is told of the releases, which ask for a sign-in. */
  novelty: (provider: string) =>
    invoke<Novelty>("novelty", { provider }),
  /** Whether songs of `provider` can be downloaded. */
  offersDownloads: (provider: string) =>
    invoke<boolean>("offers_downloads", { provider }),
  /** The file with the picture at `address`, when it came with a download. */
  offlineCover: (address: string) =>
    invoke<string | null>("offline_cover", { address }),
  /** The same plays as `kept_recents`, which holds all of them. */
  olderPlays: (provider: string) =>
    invoke<PlayLog>("older_plays", { provider }),
  /** Fills the library of an account, from the last launch at once and then from the provider. The listener hears of every step, and this returns when the load has ended. `refresh` reads a library again that was read already. */
  openLibrary: (provider: string, refresh: boolean) =>
    invoke<void>("open_library", { provider, refresh }),
  /** Finds what a link points at. Nothing is opened, the item says which account it belongs to. */
  openLink: (text: string) =>
    invoke<LinkAnswer>("open_link", { text }),
  pause: () =>
    invoke<Playback>("pause"),
  /** Plays `track_ids` of `provider` starting at `index` and queues the rest. The ids are ones the core handed out in a listing.  Like every call that stands for a tap on the player, it answers at once with what the tap will lead to. The player's own word follows through the listener with the same `tap` or a later one, and counts for more. */
  play: (provider: string, trackIds: string[], index: number, origin: Origin | null) =>
    invoke<Playback>("play", { provider, trackIds, index, origin }),
  /** Plays a whole collection from the song it opens with, which is a random one when shuffle is on. `shuffled` turns shuffle on first. */
  playAll: (provider: string, trackIds: string[], shuffled: boolean, origin: Origin | null) =>
    invoke<Playback>("play_all", { provider, trackIds, shuffled, origin }),
  /** Reads a whole collection and plays it, in a random order with `shuffled`. Whatever else was started meanwhile wins. */
  playCollection: (provider: string, origin: Origin, shuffled: boolean) =>
    invoke<void>("play_collection", { provider, origin, shuffled }),
  /** Plays the curve last drawn by hand and turns the equalizer on. */
  playDrawnCurve: () =>
    invoke<void>("play_drawn_curve"),
  /** Plays a whole collection at once when `known`, the songs a page shows of it, is all there is of it. Otherwise it answers nothing, and `play_collection` reads the rest first. */
  playKnown: (provider: string, origin: Origin, shuffled: boolean, known: string[]) =>
    invoke<Playback | null>("play_known", { provider, origin, shuffled, known }),
  /** Plays the account `provider` on `device` from now on, the current song first. */
  playOn: (provider: string, device: PlaybackDevice) =>
    invoke<void>("play_on", { provider, device }),
  /** Waits for the Spotify app on this phone, which the app opens right after this call, and plays the account `provider` there. The music has to start while Spotify is in front, since iOS puts it to sleep soon after. Answers false when it did not turn up. */
  playOnThisPhone: (provider: string) =>
    invoke<boolean>("play_on_this_phone", { provider }),
  /** Plays a preset and turns the equalizer on. */
  playPreset: (preset: EqualizerPreset) =>
    invoke<void>("play_preset", { preset }),
  /** What plays now, as last reported. */
  playback: () =>
    invoke<Playback>("playback"),
  /** The playlist's header and its first tracks. `finish_playlist` reads the rest. */
  playlist: (provider: string, id: string) =>
    invoke<PlaylistDetail>("playlist", { provider, id }),
  /** Those of `track_ids` the playlist holds already. */
  playlistHolds: (provider: string, id: string, trackIds: string[]) =>
    invoke<string[]>("playlist_holds", { provider, id, trackIds }),
  /** The songs of a playlist opened before, as far as they are read, sorted and filtered. Only the lists of the library have headings. */
  playlistRows: (provider: string, id: string, wanted: Arrangement) =>
    invoke<SongList>("playlist_rows", { provider, id, wanted }),
  /** Every song of a playlist in its own order, read anew, for an editor to change. */
  playlistTracks: (provider: string, id: string) =>
    invoke<Track[]>("playlist_tracks", { provider, id }),
  /** Every setting as it stands for the account on show. What depends on its service is there once it is signed in. */
  preferences: () =>
    invoke<Preferences>("preferences"),
  /** Starts the track over when it is more than a few seconds in, and steps back otherwise. */
  previous: () =>
    invoke<Playback>("previous"),
  /** Reads the page of an account anew. `Account::page` is the id of the listener's own. While covers for its playlists are borrowed from their songs, the page without them is in `sink`. */
  profile: (provider: string, id: string, sink: (told: ProfileSink) => void) =>
    invoke<ProfileDetail>("profile", { provider, id, sink: channel(sink) }),
  /** The people around an account after the first `known`, which the app shows already. It asks the service only when none of those are read yet. A list that breaks on a later page ends there. */
  profilePeople: (provider: string, id: string, circle: ProfileCircle, known: number) =>
    invoke<PeoplePage>("profile_people", { provider, id, circle, known }),
  /** Reads a collection into the queue. */
  queueCollection: (provider: string, origin: Origin, place: QueuePlace) =>
    invoke<QueueAnswer>("queue_collection", { provider, origin, place }),
  /** Puts songs the core handed out into the queue. Ones the provider does not stream stay out. */
  queueTracks: (provider: string, trackIds: string[], place: QueuePlace) =>
    invoke<QueueAnswer>("queue_tracks", { provider, trackIds, place }),
  /** Takes one step with the feed of new releases and returns when that has ended. The listener hears of everything that lands on the way, and `release_feed` tells what is there. */
  readReleases: (provider: string, step: ReleaseStep, listener: (told: ReleaseListener) => void) =>
    invoke<void>("read_releases", { provider, step, listener: channel(listener) }),
  /** Whether the listener reposted a song. The first call reads every repost of the account, and `is_reposted` knows any song from then on. */
  readReposted: (provider: string, trackId: string) =>
    invoke<boolean>("read_reposted", { provider, trackId }),
  /** Looks for a playlist that no page has opened since the launch among those kept on the disk, and says whether `kept_playlist` has it now. Without a network the downloaded copy goes first. */
  recallPlaylist: (provider: string, id: string) =>
    invoke<boolean>("recall_playlist", { provider, id }),
  /** The same plays as `kept_recents`, since the provider is not asked for the ones it knows of. */
  recents: (provider: string) =>
    invoke<PlayLog>("recents", { provider }),
  /** Reads a playlist whose songs have changed and gives it its new picture where the library lists it. Many services draw it from the songs. */
  redrawPlaylist: (provider: string, id: string) =>
    invoke<Playlist>("redraw_playlist", { provider, id }),
  /** The new releases of the chosen kinds as far as they are read, grouped by when they came out. */
  releaseFeed: (provider: string, kinds: ReleaseFilter[]) =>
    invoke<ReleaseFeed>("release_feed", { provider, kinds }),
  /** Removes every download of every service. */
  removeAllDownloads: () =>
    invoke<void>("remove_all_downloads"),
  /** Removes a collection, or cancels it while it is on its way. A song stays that was also picked by itself or is part of another collection. */
  removeDownloadedCollection: (provider: string, kind: CollectionKind, id: string) =>
    invoke<void>("remove_downloaded_collection", { provider, kind, id }),
  /** Removes songs, or cancels them while they are on their way. */
  removeDownloadedTracks: (provider: string, trackIds: string[]) =>
    invoke<void>("remove_downloaded_tracks", { provider, trackIds }),
  /** Takes a song out of the plays kept on this phone. */
  removeFromHistory: (provider: string, trackId: string) =>
    invoke<void>("remove_from_history", { provider, trackId }),
  /** Takes every copy of the songs out of the playlist. */
  removeFromPlaylist: (provider: string, id: string, trackIds: string[]) =>
    invoke<void>("remove_from_playlist", { provider, id, trackIds }),
  /** Sends a member out of the session. Only the host can. */
  removeFromSession: (member: string) =>
    invoke<void>("remove_from_session", { member }),
  /** Removes one play, which only a play with a time can be. It may be one of an account that is not on this phone, which the history of a Sonora account shows as well. */
  removePlay: (provider: string, trackId: string, at: number) =>
    invoke<void>("remove_play", { provider, trackId, at }),
  removeQueued: (uid: string) =>
    invoke<void>("remove_queued", { uid }),
  /** Reads a playlist its page already shows anew, to its last song. `playlist_rows` has the new rows once it returns, and the old ones when it fails. */
  renewPlaylist: (provider: string, id: string) =>
    invoke<void>("renew_playlist", { provider, id }),
  /** Brings back the sign-in kept for `slug`, and the queue of the last launch when it played from there. Answers nothing when no sign-in is kept, and an account marked as away when its service cannot be reached. The app calls it once for every kept account when it starts, and what is asked of an account meanwhile waits for it. */
  restore: (slug: string) =>
    invoke<Account | null>("restore", { slug }),
  resume: () =>
    invoke<Playback>("resume"),
  /** Tries what failed or waits for its service once more, at once. */
  retryDownloads: (provider: string) =>
    invoke<void>("retry_downloads", { provider }),
  /** Keeps `address` as the server sessions go through once a Sonora Sessions server answers there. */
  saveSessionServer: (address: string) =>
    invoke<SessionServerAnswer>("save_session_server", { address }),
  /** Everything saved besides songs, from the last launch or `fresh` from the provider. A kind that fails to load comes back as it was, or is left out when nothing of it is known. */
  savedIds: (provider: string, fresh: boolean) =>
    invoke<SavedIds>("saved_ids", { provider, fresh }),
  /** Every scrobbling service and how it stands. */
  scrobblers: () =>
    invoke<Scrobbler[]>("scrobblers"),
  /** Whether plays from the account `slug` go to the linked scrobbling services. */
  scrobbles: (slug: string) =>
    invoke<boolean>("scrobbles", { slug }),
  /** Searches `provider` and returns when the last of it has landed in `sink`. The next search stops this one, which then fails, and an empty query forgets what the last one found. A link to something of the provider finds that and what is named like it. */
  search: (provider: string, query: string, sink: (told: SearchSink) => void) =>
    invoke<void>("search", { provider, query, sink: channel(sink) }),
  seek: (positionMs: number) =>
    invoke<void>("seek", { positionMs }),
  /** Asks the server of `slug` for its libraries. */
  serverLibraries: (slug: string) =>
    invoke<ServerLibraries>("server_libraries", { slug }),
  /** Every service the app can sign in to, in the order the sign-in page lists them. */
  services: () =>
    invoke<Service[]>("services"),
  /** Turns the similar tracks that follow the queue on or off. */
  setAutoplay: (on: boolean) =>
    invoke<Playback>("set_autoplay", { on }),
  /** Leaves songs made by AI out of the queue. One the listener starts still plays. */
  setBlockAi: (on: boolean) =>
    invoke<void>("set_block_ai", { on }),
  setBlurLyrics: (on: boolean) =>
    invoke<void>("set_blur_lyrics", { on }),
  /** Changes how songs are kept. A smaller cache lets go of the songs played longest ago, and without one every played song goes. */
  setDownloadSettings: (settings: DownloadSettings) =>
    invoke<void>("set_download_settings", { settings }),
  setEqualizer: (on: boolean) =>
    invoke<void>("set_equalizer", { on }),
  setGapless: (on: boolean) =>
    invoke<void>("set_gapless", { on }),
  /** Puts a song or an album into the library, or takes it out. */
  setInLibrary: (provider: string, kind: ItemKind, id: string, present: boolean) =>
    invoke<void>("set_in_library", { provider, kind, id, present }),
  setKaraoke: (on: boolean) =>
    invoke<void>("set_karaoke", { on }),
  /** Turns peaks over full scale down while the equalizer is on, so a boost does not clip. */
  setLimiter: (on: boolean) =>
    invoke<void>("set_limiter", { on }),
  /** Shows lyrics and looks them up, or does neither. */
  setLyrics: (on: boolean) =>
    invoke<void>("set_lyrics", { on }),
  setLyricsSource: (name: string, on: boolean) =>
    invoke<void>("set_lyrics_source", { name, on }),
  setNormalisation: (on: boolean) =>
    invoke<void>("set_normalisation", { on }),
  setOfficialSessionServer: (on: boolean) =>
    invoke<void>("set_official_session_server", { on }),
  setPlaylistPublic: (provider: string, id: string, isPublic: boolean) =>
    invoke<void>("set_playlist_public", { provider, id, public: isPublic }),
  /** Follows an account or stops following it. `kept_profile` counts the listener in once this returns, and an account that puts out music is an artist in the library then too. */
  setProfileFollowed: (provider: string, id: string, followed: boolean) =>
    invoke<void>("set_profile_followed", { provider, id, followed }),
  setRepeat: (repeat: Repeat) =>
    invoke<Playback>("set_repeat", { repeat }),
  /** Reposts a song to the listener's followers, or takes the repost back. */
  setReposted: (provider: string, trackId: string, reposted: boolean) =>
    invoke<void>("set_reposted", { provider, trackId, reposted }),
  /** Makes the romanization the main line, over the original text, or puts it back beneath. */
  setRomanizedFirst: (on: boolean) =>
    invoke<void>("set_romanized_first", { on }),
  setRomanizedLyrics: (on: boolean) =>
    invoke<void>("set_romanized_lyrics", { on }),
  setRomanizedSystem: (system: WritingSystem, on: boolean) =>
    invoke<void>("set_romanized_system", { system, on }),
  /** Keeps an album, playlist or artist in the library or drops it, and the lists with it. */
  setSaved: (provider: string, kind: SavedKind, id: string, saved: boolean) =>
    invoke<void>("set_saved", { provider, kind, id, saved }),
  /** Switches a linked service on or off without unlinking it. */
  setScrobbler: (id: string, on: boolean) =>
    invoke<void>("set_scrobbler", { id, on }),
  setScrobbles: (slug: string, on: boolean) =>
    invoke<void>("set_scrobbles", { slug, on }),
  setScrollPlainLyrics: (on: boolean) =>
    invoke<void>("set_scroll_plain_lyrics", { on }),
  setShuffle: (on: boolean) =>
    invoke<Playback>("set_shuffle", { on }),
  /** Switches Sonora Remote, by which the listener's devices share one playback and control each other. A phone without it plays by itself: the others neither see it nor what plays here. Friends still do, and the history is kept in step either way. */
  setSonoraRemote: (on: boolean) =>
    invoke<void>("set_sonora_remote", { on }),
  /** Switches SponsorBlock, which passes over sections that are no music. */
  setSponsorblock: (on: boolean) =>
    invoke<void>("set_sponsorblock", { on }),
  /** Changes how a service streams on one kind of network. The playing song loads again where it is when that changes it. */
  setStream: (kind: string, network: StreamNetwork, ask: StreamAsk) =>
    invoke<void>("set_stream", { kind, network, ask }),
  /** Lays bass and treble over the curve, in decibels, and turns the equalizer on. */
  setTone: (bass: number, treble: number, settled: boolean) =>
    invoke<void>("set_tone", { bass, treble, settled }),
  setTrackLiked: (provider: string, id: string, liked: boolean) =>
    invoke<void>("set_track_liked", { provider, id, liked }),
  setWordedLyricsFirst: (on: boolean) =>
    invoke<void>("set_worded_lyrics_first", { on }),
  /** Says that the notice with this `undo` is gone, so the next song that is removed gets one of its own. */
  settleQueue: (undo: number) =>
    invoke<void>("settle_queue", { undo }),
  /** Makes a link that has to be asked for: the sono.rs one with `universal`, or one of the server's own. The page of a sono.rs link is prepared behind it for whoever opens it. */
  shareLink: (provider: string, kind: ItemKind, id: string, universal: boolean) =>
    invoke<string>("share_link", { provider, kind, id, universal }),
  /** How an item can be shared, without asking anyone. */
  shareWays: (provider: string, kind: ItemKind, id: string) =>
    invoke<ShareWays>("share_ways", { provider, kind, id }),
  /** Says which account the pages show, or that there is none. Going from one account to another stops the music and empties the queue. Naming the account that is shown already changes nothing, and neither does the first call after the start. */
  showAccount: (slug: string | null) =>
    invoke<void>("show_account", { slug }),
  /** Signs in to `slug`. It returns once the provider has a session or gave up, and asks for whatever it needs on the way through `prompts`. The app shows the account from then on, so one that was not on show before stops the music as `show_account` does. */
  signIn: (slug: string, request: SignInRequest, prompts: (told: SignInPrompts) => void) =>
    invoke<Account>("sign_in", { slug, request, prompts: channel(prompts) }),
  /** Signs out of `slug`. When the pages showed it, nothing goes on playing. */
  signOut: (slug: string) =>
    invoke<void>("sign_out", { slug }),
  /** The first songs of a song's radio, which its page offers to play after it. A radio differs from one asking to the next, so a page opened again gets the same songs for a while. Played as they are listed, their origin is the radio of the song. */
  similarSongs: (provider: string, trackId: string) =>
    invoke<Track[]>("similar_songs", { provider, trackId }),
  /** Stops the music in `minutes`. */
  sleepAfter: (minutes: number) =>
    invoke<Playback>("sleep_after", { minutes }),
  /** Stops the music once the playing track is over. */
  sleepAtEndOfTrack: () =>
    invoke<Playback>("sleep_at_end_of_track"),
  /** What a song is, which its page shows first. */
  song: (provider: string, trackId: string) =>
    invoke<SongDetail>("song", { provider, trackId }),
  /** Who plays a song the most and who of the people the listener follows liked it, read anew. Empty on a service that tells neither. */
  songAudience: (provider: string, trackId: string) =>
    invoke<SongAudience>("song_audience", { provider, trackId }),
  /** The large picture of a song's cover, as the desktop finds it: worked out from the address where the provider can, else read from the song's album. Nothing when there is no larger one. */
  songCover: (provider: string, cover: string, albumId: string | null) =>
    invoke<string | null>("song_cover", { provider, cover, albumId }),
  /** Everyone the provider credits on a song beyond its artists. */
  songCredits: (provider: string, trackId: string) =>
    invoke<SongCredit[]>("song_credits", { provider, trackId }),
  /** What the service of a song offers for it. Nothing while its account is not there. */
  songFeatures: (provider: string, trackId: string) =>
    invoke<SongFeatures>("song_features", { provider, trackId }),
  /** How often the listener played a song and since when they like it. It asks no service for the plays, only the history on this phone. */
  songListening: (provider: string, trackId: string) =>
    invoke<SongListening>("song_listening", { provider, trackId }),
  /** The counts, the description and the label of a song, read anew. */
  songNotes: (provider: string, trackId: string) =>
    invoke<SongNotes>("song_notes", { provider, trackId }),
  /** Who made a song. It can take seconds, and may be asked for together with `song`. */
  songPeople: (provider: string, trackId: string) =>
    invoke<SongPeople>("song_people", { provider, trackId }),
  /** How tall each of `bars` bars of a song's waveform stands, from 0 to 1. They are spread over the song's own range, so a loud song is no slab, and a bar at 0 still wants a sliver of height. Nothing for a song without a waveform. */
  songWaveform: (provider: string, trackId: string, bars: number) =>
    invoke<number[] | null>("song_waveform", { provider, trackId, bars }),
  /** The Sonora account the phone is signed in to. */
  sonoraAccount: () =>
    invoke<SonoraAccount | null>("sonora_account"),
  /** Pauses because something else took the sound, such as a call or headphones that came off. In a session the others play on, and the next play takes it up where it is by then. */
  standAside: () =>
    invoke<Playback>("stand_aside"),
  /** Plays songs like those of a collection, or a station when `origin` is one. Whatever else was started meanwhile wins. */
  startCollectionRadio: (provider: string, origin: Origin) =>
    invoke<void>("start_collection_radio", { provider, origin }),
  /** Plays a song and then songs like it, for as long as the provider has more. Answers nothing when the song is not known any more. */
  startRadio: (provider: string, trackId: string) =>
    invoke<Playback | null>("start_radio", { provider, trackId }),
  /** Starts a session on the account on show. Its code comes through the listener. */
  startSession: () =>
    invoke<void>("start_session"),
  /** Steps back to the track before, as a swipe across the cover does. */
  stepBack: () =>
    invoke<Playback>("step_back"),
  /** Makes the text of the lyrics one step larger or smaller, as far as it goes. */
  stepLyricsScale: (larger: boolean) =>
    invoke<void>("step_lyrics_scale", { larger }),
  /** Says which source the lyrics on show for a song are from, as [`Lyrics::source`](crate::Lyrics::source) names it, or that none are shown. Other devices show the lyrics of the same source while the song plays here. */
  tellLyrics: (provider: string, trackId: string, source: string | null) =>
    invoke<void>("tell_lyrics", { provider, trackId, source }),
  togglePlay: () =>
    invoke<Playback>("toggle_play"),
  /** The most decibels bass and treble go up or down. */
  toneReach: () =>
    invoke<number>("tone_reach"),
  /** Where a song stands, or nothing when it was never asked for. */
  trackDownload: (provider: string, trackId: string) =>
    invoke<DownloadState | null>("track_download", { provider, trackId }),
  /** Puts back the songs that the notice with this `undo` said were taken out of the queue. */
  undoQueue: (undo: number) =>
    invoke<void>("undo_queue", { undo }),
  /** Forgets the account of a scrobbling service. */
  unlinkScrobbler: (id: string) =>
    invoke<void>("unlink_scrobbler", { id }),
};
