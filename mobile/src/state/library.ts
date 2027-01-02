// What the listener keeps: favorites, and the albums, artists and playlists of the library.
import { createEffect, createSignal, on } from "solid-js";
import { hear } from "../bridge";
import { core, type Arrangement, type Playlist, type SavedKind, type Track } from "../core";
import { t } from "../i18n";
import { account, slug } from "./accounts";
import { toast } from "./toasts";

const [liked, setLiked] = createSignal<ReadonlySet<string>>(new Set<string>());
const [saved, setSaved] = createSignal<Record<SavedKind, ReadonlySet<string>>>({
  Album: new Set(), Playlist: new Set(), Artist: new Set(),
});
/** The playlists of the library, as the sheet that adds songs to one lists them. */
export const [playlists, setPlaylists] = createSignal<Playlist[]>([]);
/** Counts the changes of the library, so a page that shows a part of it reads it again. */
export const [changes, setChanges] = createSignal(0);

export const isLiked = (track: Track) => liked().has(track.id);
export const isSaved = (kind: SavedKind, id: string) => saved()[kind].has(id);
export const WHOLE: Arrangement = {
  sorting: null, seed: 0,
  sieve: { duration: null, years: null, tracks: null, hideExplicit: false, favorites: false, byYou: false },
};

const withOrWithout = (set: ReadonlySet<string>, id: string, kept: boolean) => {
  const next = new Set(set);
  kept ? next.add(id) : next.delete(id);
  return next;
};

async function read(slug: string) {
  const [ids, songs] = await Promise.allSettled([core.savedIds(slug, false), core.likedTracks(slug, false)]);
  if (slug !== account()?.slug) return;
  if (songs.status === "fulfilled") setLiked(new Set(songs.value.map((track) => track.id)));
  if (ids.status === "fulfilled") {
    const { albums, artists, playlists } = ids.value;
    setSaved({
      Album: new Set(albums), Artist: new Set(artists), Playlist: new Set(playlists?.map((one) => one.id)),
    });
    setPlaylists(playlists ?? []);
  }
}

export async function like(track: Track, kept = !isLiked(track)) {
  setLiked((before) => withOrWithout(before, track.id, kept));
  try {
    await core.setTrackLiked(track.provider, track.id, kept);
    if (!kept) toast(t("toast-favorite-removed", { name: track.name }));
  } catch {
    setLiked((before) => withOrWithout(before, track.id, !kept));
    toast(t(kept ? "toast-library-add-failed" : "toast-library-remove-failed", { name: track.name }), { failed: true });
  }
}

export async function save(provider: string, kind: SavedKind, id: string, name: string, kept = !isSaved(kind, id)) {
  const set = (kept: boolean) => setSaved((before) => ({ ...before, [kind]: withOrWithout(before[kind], id, kept) }));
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
  createEffect(on(() => [slug(), account()?.away] as const, ([slug]) => {
    setLiked(new Set<string>());
    setSaved({ Album: new Set(), Playlist: new Set(), Artist: new Set() });
    setPlaylists([]);
    if (slug) void read(slug);
  }));
  // A library that fills reports every step, and one look at the end of a burst is enough.
  let due = 0;
  hear((event) => {
    if (event.kind !== "library" || event.value !== slug()) return;
    clearTimeout(due);
    due = window.setTimeout(() => {
      setChanges((count) => count + 1);
      void read(slug());
    }, 250);
  });
}
