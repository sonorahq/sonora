// The way to the Rust half. In a plain browser, where there is none, `dev/mock.ts` answers, so the
// interface can be worked on without a phone.
import { Channel, convertFileSrc, invoke as tauriInvoke, isTauri } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import type {
  DownloadState, Playback, PlayerNotice, Problem, Queue, SessionNotice, SignInProblem, Together, Track, WebSignIn,
} from "./core";

/** A folder of the phone that songs are saved in. */
export interface Folder { tree: string; name: string }
export type SaveKind = "Song" | "Album" | "Playlist";
/** Songs to save together. An album and a playlist get a folder of their own. */
export interface SaveJob {
  provider: string; kind: SaveKind; id: string; cover: string | null; name: string; artists: string | null;
  tracks: Track[];
  /** What the notification says meanwhile. */
  note: string;
}
/** How far saving is. `kept` are files that were there already. */
export interface Saves {
  total: number; saved: number; kept: number; failed: number; name: string | null; waiting: "Offline" | "Metered" | null;
  jobs: SaveStanding[];
}
/** How far one job is. `share` counts the song on its way as well, from 0 to 1. */
export interface SaveStanding {
  provider: string; kind: SaveKind; id: string; name: string; cover: string | null;
  total: number; through: number; failed: number; share: number;
}

/** What the core reports by itself, as `host.rs` names it. */
export type CoreEvent =
  | { kind: "playback"; value: Playback }
  | { kind: "progress"; value: { positionMs: number; durationMs: number } }
  | { kind: "queue"; value: Queue }
  | { kind: "problem"; value: Problem }
  | { kind: "notice"; value: PlayerNotice }
  | { kind: "session"; value: Together }
  | { kind: "sessionNotice"; value: SessionNotice }
  | { kind: "sessionFollows"; value: string }
  | { kind: "accounts"; value: string | null }
  | { kind: "lapsed"; value: { slug: string; problem: SignInProblem } }
  | { kind: "library"; value: string }
  | { kind: "downloads" | "downloadsProgress"; value: null }
  | { kind: "saves"; value: Saves }
  | { kind: "sonoraAccount" | "sonoraDismissed" | "history" | "devices"; value: null };

const native = isTauri();
const mock = import.meta.env.DEV && !native ? import("./dev/mock") : null;
const hearers = new Set<(event: CoreEvent) => void>();

export function invoke<T>(name: string, args: Record<string, unknown> = {}): Promise<T> {
  if (mock) return mock.then((mock) => mock.answer(name, args)) as Promise<T>;
  return started!.then(() => tauriInvoke<T>(name, args));
}

/** What a command reports to while it runs. */
export function channel<T>(told: (value: T) => void): unknown {
  if (!native) return told;
  const channel = new Channel<T>();
  channel.onmessage = told;
  return channel;
}

/** Calls `hearer` with everything the core reports from now on. */
export function hear(hearer: (event: CoreEvent) => void): () => void {
  hearers.add(hearer);
  return () => hearers.delete(hearer);
}

const tell = (event: CoreEvent) => hearers.forEach((hearer) => hearer(event));
/** The page may load before the core has started, and a call made by then would fail. It listens first,
 *  so nothing falls between what a call answers and what is reported after it. */
const started = native ? listen<CoreEvent>("core", ({ payload }) => tell(payload)).then(() => tauriInvoke<void>("started")) : null;
mock?.then((mock) => mock.start(tell));

/** Where the page loads the picture at `address` from, which is always through the core. */
export function picture(address: string): string {
  return native ? convertFileSrc(address, "cover") : address;
}

export const phone = {
  signIn: (web: WebSignIn) => invoke<string | null>("sign_in_page", { web }),
  openUrl: (url: string) => invoke<void>("open_url", { url }),
  share: (text: string) => invoke<void>("share_text", { text }),
  returnHere: () => invoke<void>("return_here"),
  leave: () => invoke<void>("leave"),
  /** The queue as it was last reported, or nothing before there was one. */
  queue: () => invoke<Queue | null>("queue_now"),
  folder: () => invoke<Folder | null>("saving_folder"),
  pickFolder: () => invoke<Folder | null>("pick_saving_folder"),
  /** Answers how many songs are saved now, without those the service does not play. */
  save: (job: SaveJob) => invoke<number>("save_songs", { job }),
  saves: () => invoke<Saves>("saves_now"),
  cancelSaves: () => invoke<void>("cancel_saves"),
  /** Where songs stand among the downloads and how much of each is in, in the order of `ids`. */
  trackDownloads: (provider: string, ids: string[]) => invoke<([DownloadState, number] | null)[]>("track_downloads", { provider, ids }),
  /** The next songs that go with a playlist which holds `held`. Every call answers with new ones. */
  suggestSongs: (provider: string, id: string, held: string[], count: number) =>
    invoke<Track[]>("suggest_songs", { provider, id, held, count }),
  bars: (look: "light" | "dark") => invoke<void>("bars", { look }),
};
