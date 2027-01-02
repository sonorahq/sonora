// Where the listener is. Every tab keeps a stack of pages of its own, as the apps of a phone do.
import { createSignal, onCleanup } from "solid-js";
import { createStore, produce } from "solid-js/store";
import { smoothly } from "../motion";
import type { BrowsePage, Playlist } from "../core";

export type Tab = "home" | "search" | "library" | "releases" | "recents";
export type SettingsPage =
  | "accounts" | "appearance" | "language" | "playback" | "quality" | "sound" | "lyrics"
  | "lyrics-sources" | "storage" | "scrobbling" | "sonora" | "sessions" | "about";

export type Place =
  | { at: "tab" }
  | { at: "album" | "artist" | "playlist" | "artist-songs" | "user" | "song"; provider: string; id: string; name?: string; cover?: string | null; seed?: Playlist }
  | { at: "edit-playlist"; provider: string; id: string; seed: Playlist }
  | { at: "folder"; provider: string; id: string; name: string }
  | { at: "browse"; provider: string; page: BrowsePage; name: string }
  | { at: "settings" }
  | { at: "setting"; page: SettingsPage }
  | { at: "downloads" };

export interface Entry { key: number; place: Place }

export const TABS: Tab[] = ["home", "search", "library", "releases", "recents"];
let keys = 0;
const entry = (place: Place): Entry => ({ key: ++keys, place });

export const [stacks, setStacks] = createStore(
  Object.fromEntries(TABS.map((tab) => [tab, [entry({ at: "tab" })]])) as Record<Tab, Entry[]>,
);
export const [tab, setTab] = createSignal<Tab>("home");
/** Which side the tab on screen came from: 1 from the end, -1 from the start. */
export const [way, setWay] = createSignal(1);
/** The tabs shown so far. A tab draws nothing before it is first opened. */
export const [opened, setOpened] = createSignal<Set<Tab>>(new Set(["home"]));
export const [playerOpen, setPlayerOpen] = createSignal(false);

/** Opens a page over the one on screen. What covers the page, such as the player, folds away. */
export function open(place: Place) {
  setPlayerOpen(false);
  const top = stacks[tab()].at(-1)!.place;
  if (JSON.stringify(top) === JSON.stringify(place)) return;
  setStacks(tab(), produce((stack) => void stack.push(entry(place))));
}

/** Drops the page on top. The stack animates it out, so only it calls this. */
export function dropTop(of: Tab) {
  setStacks(of, produce((stack) => void (stack.length > 1 && stack.pop())));
}

type Leaving = () => void;
const leaving = new Map<Tab, Leaving>();
/** Names how a tab slides its top page away. */
export const slidesWith = (of: Tab, leave: Leaving) => leaving.set(of, leave);

/** The pages that ask before they are left, by their key, and whether they have reason to now. */
const keepers = new Map<number, { wants: () => boolean; ask: () => void }>();
/** Has the page on top call `ask` in place of leaving while it `wants` to stay. What this answers with
 *  takes that very page away without asking, wherever the listener is by then. */
export function asksFirst(wants: () => boolean, ask: () => void): () => void {
  const { key } = stacks[tab()].at(-1)!;
  keepers.set(key, { wants, ask });
  onCleanup(() => keepers.delete(key));
  return () => {
    const of = TABS.find((tab) => stacks[tab].some((one) => one.key === key));
    if (!of) return;
    if (of === tab() && stacks[of].at(-1)!.key === key) return void leave();
    // Nobody sees it, so it goes without a slide.
    setStacks(of, (stack) => stack.filter((one) => one.key !== key));
  };
}
const stays = (one: Entry) => !!keepers.get(one.key)?.wants();
/** Whether the page on top of a tab would rather stay. */
export const wantsToStay = (of: Tab) => stays(stacks[of].at(-1)!);

/** Goes back one page, or answers false on the first one. A page may ask first. */
export function back(): boolean {
  if (stacks[tab()].length < 2) return false;
  if (!wantsToStay(tab())) return leave();
  keepers.get(stacks[tab()].at(-1)!.key)!.ask();
  return true;
}

/** Goes back one page without asking. */
export function leave(): boolean {
  leaving.get(tab())?.();
  return true;
}

/** Shows a tab. The one on screen goes back to its first page, and from there to its top. */
export function show(next: Tab) {
  setPlayerOpen(false);
  if (next !== tab()) {
    setWay(TABS.indexOf(next) > TABS.indexOf(tab()) ? 1 : -1);
    setOpened((before) => new Set(before).add(next));
    setTab(next);
    return;
  }
  if (stacks[next].length > 1) {
    // Only the page on top is seen leaving, so the ones between go without a word. One with unsaved
    // changes keeps them all, and the way back is a page at a time.
    if (!stacks[next].some(stays)) setStacks(next, (stack) => [stack[0], stack.at(-1)!]);
    back();
  } else {
    document.querySelector(`[data-tab="${next}"] [data-scroller]`)?.scrollTo({ top: 0, behavior: smoothly() });
  }
}
