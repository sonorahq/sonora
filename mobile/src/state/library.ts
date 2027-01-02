// What the listener keeps: favorites, and the albums, artists and playlists of the library. Each account
// has its own, since a page of one stays open while another is on show.
import { createEffect, createSignal, on, untrack } from "solid-js";
import { hear } from "../bridge";
import { core, type Arrangement, type Playlist, type SavedKind, type Track } from "../core";
import { t } from "../i18n";
import { account, accounts, slug } from "./accounts";
import { toast } from "./toasts";

interface Kept { liked: ReadonlySet<string>; saved: Record<SavedKind, ReadonlySet<string>>; playlists: Playlist[] }
const NOTHING: Kept = { liked: new Set(), saved: { Album: new Set(), Playlist: new Set(), Artist: new Set() }, playlists: [] };
const [kept, setKept] = createSignal<ReadonlyMap<string, Kept>>(new Map());
/** The accounts that were read, each from its sign-in to its sign-out, with how often that was. What
 *  still comes in for one that has left since is dropped. */
const sessions = new Map<string, { reads: number }>();
/** Counts the changes of the library, so a page that shows a part of it reads it again. */
export const [changes, setChanges] = createSignal(0);

/** What an account keeps. One that nobody asked about yet is read. */
function of(provider: string): Kept {
  if (accounts().some((one) => one.slug === provider) && !sessions.has(provider)) void read(provider);
  return kept().get(provider) ?? NOTHING;
}
export const isLiked = (track: Track) => of(track.provider).liked.has(track.id);
export const isSaved = (provider: string, kind: SavedKind, id: string) => of(provider).saved[kind].has(id);
/** The playlists of an account's library, as the sheet that adds songs to one lists them. */
export const playlistsOf = (provider: string) => of(provider).playlists;
export const WHOLE: Arrangement = {
  sorting: null, seed: 0,
  sieve: { duration: null, years: null, tracks: null, hideExplicit: false, favorites: false, byYou: false },
};

const withOrWithout = (set: ReadonlySet<string>, id: string, kept: boolean) => {
  const next = new Set(set);
  kept ? next.add(id) : next.delete(id);
  return next;
};

function session(provider: string) {
  const open = sessions.get(provider) ?? { reads: 0 };
  sessions.set(provider, open);
  return open;
}
/** Changes what an account keeps, unless it was signed out since `during`. */
function change(provider: string, during: object, make: (before: Kept) => Partial<Kept>) {
  if (sessions.get(provider) !== during) return;
  setKept((all) => {
    const before = all.get(provider) ?? NOTHING;
    return new Map(all).set(provider, { ...before, ...make(before) });
  });
}

async function read(provider: string) {
  const during = session(provider);
  const mine = ++during.reads;
  const [ids, songs] = await Promise.allSettled([core.savedIds(provider, false), core.likedTracks(provider, false)]);
  if (mine !== during.reads) return;
  change(provider, during, () => ({
    ...(songs.status === "fulfilled" && { liked: new Set(songs.value.map((track) => track.id)) }),
    ...(ids.status === "fulfilled" && {
      saved: { Album: new Set(ids.value.albums), Artist: new Set(ids.value.artists), Playlist: new Set(ids.value.playlists?.map((one) => one.id)) },
      playlists: ids.value.playlists ?? [],
    }),
  }));
}

export async function like(track: Track, kept = !isLiked(track)) {
  const during = session(track.provider);
  const set = (kept: boolean) => change(track.provider, during, ({ liked }) => ({ liked: withOrWithout(liked, track.id, kept) }));
  set(kept);
  try {
    await core.setTrackLiked(track.provider, track.id, kept);
    if (!kept) toast(t("toast-favorite-removed", { name: track.name }));
  } catch {
    set(!kept);
    toast(t(kept ? "toast-library-add-failed" : "toast-library-remove-failed", { name: track.name }), { failed: true });
  }
}

export async function save(provider: string, kind: SavedKind, id: string, name: string, kept = !isSaved(provider, kind, id)) {
  const during = session(provider);
  const set = (kept: boolean) => change(provider, during, ({ saved }) => ({ saved: { ...saved, [kind]: withOrWithout(saved[kind], id, kept) } }));
  set(kept);
  try {
    await core.setSaved(provider, kind, id, kept);
    toast(kept ? t("toast-library-added") : t("toast-library-removed-one", { name }));
  } catch {
    set(!kept);
    toast(t(kept ? "toast-library-add-failed" : "toast-library-remove-failed", { name }), { failed: true });
  }
}

export function followLibrary() {
  createEffect(on(accounts, (accounts) => {
    const gone = [...sessions.keys()].filter((provider) => !accounts.some((one) => one.slug === provider));
    for (const provider of gone) sessions.delete(provider);
    if (gone.length) setKept((all) => new Map([...all].filter(([provider]) => !gone.includes(provider))));
  }));
  createEffect(on(() => [slug(), account()?.away] as const, ([slug]) => slug && void read(slug)));
  // A library that fills reports every step, and one look at the end of a burst is enough.
  const due = new Map<string, number>();
  hear((event) => {
    if (event.kind !== "library") return;
    const provider = event.value;
    clearTimeout(due.get(provider));
    due.set(provider, window.setTimeout(() => {
      due.delete(provider);
      if (provider === untrack(slug)) setChanges((count) => count + 1);
      if (sessions.has(provider)) void read(provider);
    }, 250));
  });
}
