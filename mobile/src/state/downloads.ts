// What is downloaded to play inside Sonora, and how far that is.
import { createResource, createSignal, onCleanup, type Accessor } from "solid-js";
import { createStore, reconcile } from "solid-js/store";
import { hear, phone, type SaveKind } from "../bridge";
import { core, type CollectionKind, type Downloaded, type DownloadsLeft, type DownloadState, type Item, type Track } from "../core";
import { t } from "../i18n";
import { accounts } from "./accounts";
import { isThrough, saveOf, saves } from "./saves";
import { toast } from "./toasts";

/** Counts what changed about the downloads, for whatever shows them to ask again. */
export const [downloadChanges, setChanges] = createSignal(0);
export const [downloadTicks, setTicks] = createSignal(0);

/** How far something is on its way to the phone. `share` goes from 0 to 1. */
export interface Progress { state: DownloadState; share: number }
const alike = (one: Progress | null, other: Progress | null) => one?.state === other?.state && one?.share === other?.share;

export async function downloadTrack(track: Track) {
  const count = await core.downloadTracks(track.provider, [track.id]);
  if (count > 0) toast(t("toast-download-started", { name: track.name }));
}

export async function downloadCollection(provider: string, kind: CollectionKind, id: string, name: string) {
  try {
    await core.downloadCollection(provider, kind, id);
    toast(t("toast-download-started", { name }));
  } catch {
    toast(t("toast-download-failed"), { failed: true });
  }
}

/** How far a thing is that is saved as files, or nothing when it is not. */
export function saveProgress(provider: string, kind: SaveKind, id: string): Progress | null {
  const job = saveOf(provider, kind, id);
  if (!job) return null;
  if (isThrough(job)) return { state: job.failed === job.total ? "Failed" : "Done", share: 1 };
  return { state: job.share > 0 ? "Running" : "Waiting", share: job.share };
}
/** What of the two a button shows: the one that moves, and else whatever is there. */
const foremost = (downloaded: Progress | null, saved: Progress | null) =>
  saved && (saved.state === "Running" || saved.state === "Waiting") ? saved : downloaded ?? saved;

interface Watched {
  provider: string; id: string; users: number; now: Accessor<Progress | null>; set: (now: Progress | null) => void;
  /** Counts the questions about it, of which only the last one's answer is taken. */
  asks: number;
}
/** The songs that rows show, and those shown a moment ago, so scrolling back does not blink. */
const watched = new Map<string, Watched>();
const REMEMBERED = 600;
const due = new Set<Watched>();
/** Asks about songs, all those of one moment together. */
function ask(songs: Iterable<Watched>) {
  if (!due.size) queueMicrotask(() => {
    const asked = [...due];
    due.clear();
    for (const provider of new Set(asked.map((one) => one.provider))) {
      const songs = asked.filter((one) => one.provider === provider);
      const turns = songs.map((song) => ++song.asks);
      phone.trackDownloads(provider, songs.map((song) => song.id)).then((found) => songs.forEach((song, at) => {
        if (song.asks !== turns[at]) return;
        const now = found?.[at];
        song.set(now ? { state: now[0], share: now[0] === "Done" ? 1 : now[1] } : null);
      })).catch(() => {});
    }
  });
  for (const song of songs) due.add(song);
}

/** How far one song is, followed for as long as whoever asks is drawn. */
export function songProgress(provider: string, id: string): Accessor<Progress | null> {
  const key = `${provider} ${id}`;
  let song = watched.get(key);
  if (!song) {
    const [now, set] = createSignal<Progress | null>(null, { equals: alike });
    watched.set(key, (song = { provider, id, users: 0, now, set, asks: 0 }));
    ask([song]);
  }
  const mine = song;
  mine.users++;
  onCleanup(() => {
    mine.users--;
    if (watched.size > REMEMBERED) for (const [key, one] of watched) if (!one.users) watched.delete(key);
  });
  return () => foremost(mine.now(), saveProgress(provider, "Song", id));
}

/** How far an album or a playlist is. */
export function collectionProgress(provider: string, kind: "Album" | "Playlist", id: string) {
  const [found] = createResource(downloadTicks, () => core.collectionDownload(provider, kind, id).catch(() => null));
  return () => {
    const now = found.latest;
    return foremost(now ? { state: now.state, share: now.state === "Done" ? 1 : now.share } : null, saveProgress(provider, kind, id));
  };
}

/** Something on its way, by a key of its own. */
export type Underway = Downloaded & { key: string };
const [line, setLine] = createStore<{ active: Underway[] }>({ active: [] });
export const underway = () => line.active;
/** What is still to come over all accounts, or nothing when everything is in. */
export const [left, setLeft] = createSignal<DownloadsLeft | null>(null);
/** How much of everything on its way is there, saved files included, or nothing when nothing is. */
export function overall(): number | null {
  const now = saves();
  const shares = [left()?.share, now && now.jobs.reduce((sum, job) => sum + job.share * job.total, 0) / Math.max(1, now.total)];
  const there = shares.filter((share) => share != null);
  return there.length ? there.reduce((sum, share) => sum + share, 0) / there.length : null;
}

/** The thing behind an item that can be downloaded. */
export function partsOf(item: Item): { kind: "Track" | "Album" | "Playlist"; provider: string; id: string } | null {
  const as = <K extends string>(kind: K, { provider, id }: { provider: string; id: string }) => ({ kind, provider, id });
  if ("Track" in item) return as("Track", item.Track.track);
  if ("Album" in item) return as("Album", item.Album.album);
  if ("Playlist" in item) return as("Playlist", item.Playlist.playlist);
  return null;
}
const keyOf = (one: Downloaded) => {
  const parts = partsOf(one.item);
  return parts ? `${parts.provider} ${parts.kind} ${parts.id}` : JSON.stringify(one.item);
};
/** Takes a download off the phone, or calls it off while it is on its way. */
export function dropDownload(item: Item) {
  const parts = partsOf(item);
  if (!parts) return;
  if (parts.kind === "Track") return void core.removeDownloadedTracks(parts.provider, [parts.id]);
  void core.removeDownloadedCollection(parts.provider, parts.kind, parts.id);
}

/** How long something that just came in stays in the line, so its ring is seen closing. */
const LINGER = 2200;
let reading = false;
let again = false;
/** Reads what is on its way. What changes meanwhile is read once more at the end. */
async function readLine() {
  if (reading) return void (again = true);
  reading = true;
  const providers = accounts().filter((one) => one.downloads).map((one) => one.slug);
  const [all, left] = await Promise.all([
    Promise.all(providers.map((provider) => core.downloadsUnderway(provider).catch(() => null))),
    core.downloadsLeft().catch(() => null),
  ]);
  const now = new Map(all.flatMap((one) => one?.active ?? []).map((one) => [keyOf(one), one]));
  const shown: Underway[] = [];
  const landed: string[] = [];
  for (const before of line.active) {
    const still = now.get(before.key);
    now.delete(before.key);
    if (still) shown.push({ ...still, key: before.key });
    else if (before.state === "Done") shown.push({ ...before });
    else if (await cameIn(before)) {
      shown.push({ ...before, state: "Done", done: before.total, share: 1 });
      landed.push(before.key);
    }
  }
  for (const [key, one] of now) shown.push({ ...one, key });
  // What has had its time in the line may have left it while the others were asked about.
  const there = new Set(line.active.map((one) => one.key));
  setLine("active", reconcile(shown.filter((one) => one.state !== "Done" || there.has(one.key)), { key: "key" }));
  // Their time starts once they are in the line, since asking about the others may take longer than that.
  if (landed.length) setTimeout(() => setLine("active", (active) => active.filter((one) => !landed.includes(one.key) || one.state !== "Done")), LINGER);
  setLeft(left);
  reading = false;
  if (again) {
    again = false;
    void readLine();
  }
}
async function cameIn(one: Downloaded): Promise<boolean> {
  const parts = partsOf(one.item);
  if (!parts) return false;
  const state = parts.kind === "Track" ? core.trackDownload(parts.provider, parts.id)
    : core.collectionDownload(parts.provider, parts.kind, parts.id).then((now) => now?.state);
  return (await state.catch(() => null)) === "Done";
}

export function followDownloads() {
  hear((event) => {
    if (event.kind === "accounts") void readLine();
    if (event.kind !== "downloads" && event.kind !== "downloadsProgress") return;
    const changed = event.kind === "downloads";
    if (changed) setChanges((count) => count + 1);
    setTicks((count) => count + 1);
    for (const [key, one] of watched) if (!one.users && changed) watched.delete(key);
    // What is in or was never asked for does not move by itself.
    ask([...watched.values()].filter((one) => changed || (one.now() && one.now()!.state !== "Done")));
    void readLine();
  });
}
