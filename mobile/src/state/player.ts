import { createMemo, createSignal } from "solid-js";
import { createStore, reconcile } from "solid-js/store";
import { hear, phone } from "../bridge";
import { core, type Origin, type Playback, type Problem, type Queue, type SessionNotice, type Together, type Track } from "../core";
import { t } from "../i18n";
import { account } from "./accounts";
import { toast } from "./toasts";

const IDLE: Playback = {
  track: null, origin: null, status: "Idle", positionMs: 0, durationMs: 0, shuffle: false,
  repeat: "Off", hasNext: false, hasPrevious: false, autoplay: false, quality: null, lossless: false,
  sleep: null, skipped: [], tap: 0, device: null, away: null,
};

const [now, setNow] = createStore<Playback>(structuredClone(IDLE));
export const playback = now;
export const [queue, setQueue] = createSignal<Queue>({ past: [], current: null, upcoming: [], source: null });
export const [together, setTogether] = createSignal<Together>("Apart");
/** Where the song was when the core last said so, and when that was. */
const [mark, setMark] = createSignal({ position: 0, at: 0 });

export const track = () => now.track;
export const playing = () => now.status === "Playing" || now.status === "Loading";
export const isCurrent = (one: Track) => now.track?.id === one.id && now.track?.provider === one.provider;

/** The position right now, counted on from the last report while the song plays. */
export function position(): number {
  const { position, at } = mark();
  const run = now.status === "Playing" ? performance.now() - at : 0;
  return Math.min(position + run, now.durationMs || Infinity);
}

/** How far a report may stand from the counted position, in milliseconds. */
const DRIFT = 250;

let tap = 0;
/** The last tap the player itself has reported on. */
let heard = -1;
/** Takes in what plays: what the player reports, or what a call answers a tap with. */
function take(next: Playback | null, from: "player" | "call" = "call") {
  // An answer from before the last tap would show a state the listener already left.
  if (!next || next.tap < tap) return;
  // A call only foretells what its tap leads to. Once the player has said so itself, that counts.
  if (from === "call" && next.tap <= heard) return;
  if (from === "player") heard = next.tap;
  tap = next.tap;
  // Keyed by id, so another song is another object. Whatever asks the core about the song that plays
  // watches that object and would keep the last answer if it were only filled in anew.
  setNow(reconcile(next, { key: "id" }));
  setMark({ position: next.positionMs, at: performance.now() });
}
const taken = (answer: Promise<Playback | null>) => answer.then((next) => take(next)).catch(() => {});

/** Every way to drive the player. Each shows what it does at once and lets the core correct it. */
export const player = {
  toggle() {
    const before = now.status;
    if (before === "Playing") {
      setMark({ position: position(), at: performance.now() });
      setNow("status", "Paused");
    } else if (before === "Paused") {
      setMark({ position: mark().position, at: performance.now() });
      setNow("status", "Playing");
    }
    return taken(core.togglePlay());
  },
  next: () => taken(core.next()),
  previous: () => taken(core.previous()),
  stepBack: () => taken(core.stepBack()),
  seek(positionMs: number) {
    setMark({ position: positionMs, at: performance.now() });
    return core.seek(Math.round(positionMs));
  },
  shuffle() {
    setNow("shuffle", !now.shuffle);
    return taken(core.setShuffle(now.shuffle));
  },
  repeat() {
    setNow("repeat", now.repeat === "Off" ? "All" : now.repeat === "All" ? "One" : "Off");
    return taken(core.setRepeat(now.repeat));
  },
  play(tracks: Track[], index: number, origin: Origin | null = null) {
    // A list may hold songs of several accounts, and the queue of one takes only its own.
    const { provider } = tracks[index];
    const own = (one: Track) => one.provider === provider;
    return taken(core.play(provider, tracks.filter(own).map((one) => one.id), tracks.slice(0, index).filter(own).length, origin));
  },
  playAll(tracks: Track[], shuffled: boolean, origin: Origin | null = null) {
    return taken(core.playAll(tracks[0].provider, tracks.map((one) => one.id), shuffled, origin));
  },
  jump: (uid: string) => taken(core.jump(uid)),
  autoplay: (on: boolean) => taken(core.setAutoplay(on)),
  sleepAfter: (minutes: number) => taken(core.sleepAfter(minutes)),
  sleepAtEnd: () => taken(core.sleepAtEndOfTrack()),
  cancelSleep: () => taken(core.cancelSleep()),
  device: (id: number | null) => taken(core.chooseDevice(id)),
  radio: (one: Track) => taken(core.startRadio(one.provider, one.id)),
};

/** The song before, the one on and the one after, as the cover of the player is swiped through. */
export const neighbours = createMemo(() => ({
  before: now.hasPrevious ? queue().past.at(-1)?.track ?? null : null,
  after: queue().upcoming[0]?.track ?? null,
}));

function problem(problem: Problem) {
  const name = now.track?.name ?? "";
  const service = account()?.service ?? "";
  const say = (key: string, name?: string) => toast(t(key, { name: name ?? "" }), { failed: true });
  if (typeof problem === "string") {
    switch (problem) {
      case "Offline": return say("toast-offline");
      case "TimedOut": return say("toast-track-timed-out", name);
      case "Throttled": return say("toast-throttled", service);
      case "Blocked": return say("toast-network-blocked", service);
      case "Denied": return say("toast-plan-refused", service);
      case "Gated": return say("toast-sign-in-to-play", service);
      case "Unavailable": return say("toast-track-unavailable", name);
      default: return say("toast-track-unplayable", name);
    }
  }
  if ("Stopped" in problem) return say(problem.Stopped.timedOut ? "toast-playback-timed-out" : "toast-playback-stopped");
  if ("NoRadio" in problem) return say("toast-radio-failed", problem.NoRadio.name);
  if ("DeviceLost" in problem) return say("toast-account-device-lost", problem.DeviceLost.device);
  if ("Unsubscribed" in problem) return say("toast-plan-refused", service);
  return say("toast-track-unplayable", name);
}

const SESSION_KEYS: Record<string, string> = {
  StartNeedsAccount: "toast-session-needs-provider", JoinNeedsAccount: "toast-session-join-needs-provider",
  NotFound: "toast-session-not-found", NeedsService: "toast-session-provider",
  Unsupported: "toast-session-unsupported", Full: "toast-session-full",
  TooManyTries: "toast-session-rate-limited", TooManySessions: "toast-session-too-many",
  Unreachable: "toast-session-unreachable", Failed: "toast-session-failed", Lost: "toast-session-lost",
  Ended: "toast-session-ended", Left: "toast-session-left", Removed: "toast-session-kicked",
  SongMissing: "toast-session-not-here", SongNotLooked: "toast-session-lookup-failed",
  SongClean: "toast-session-clean-only", SongFailed: "toast-session-track-failed",
};

function sessionNotice(notice: SessionNotice) {
  const [kind, inside] = typeof notice === "string" ? [notice, {}] : Object.entries(notice)[0];
  toast(t(SESSION_KEYS[kind], { name: String(Object.values(inside)[0] ?? "") }));
}

export function followPlayer() {
  let told = false;
  hear((event) => {
    switch (event.kind) {
      case "playback": return take(event.value, "player");
      case "progress": {
        // The reports arrive a little early or late. Following each would make the line twitch, so
        // only one that is really off moves it.
        if (now.status !== "Playing" || Math.abs(event.value.positionMs - position()) > DRIFT) {
          setMark({ position: event.value.positionMs, at: performance.now() });
        }
        if (event.value.durationMs !== now.durationMs) setNow("durationMs", event.value.durationMs);
        return;
      }
      case "queue": told = true; return setQueue(event.value);
      case "problem": return problem(event.value);
      case "session": return setTogether(event.value);
      case "sessionNotice": return sessionNotice(event.value);
      case "notice": {
        const notice = event.value;
        if (notice === "SleepEnded") return toast(t("toast-sleep-ended"));
        if ("KeyRefused" in notice) return toast(t("toast-scrobble-key-refused", { name: notice.KeyRefused.service }), { failed: true });
        const undo = "QueueCleared" in notice ? notice.QueueCleared.undo : notice.QueueRemoved.undo;
        const text = "QueueCleared" in notice
          ? t("toast-queue-cleared")
          : notice.QueueRemoved.count === 1
            ? t("toast-queue-removed-track", { name: notice.QueueRemoved.name })
            : t("toast-queue-removed-tracks", { count: notice.QueueRemoved.count });
        return toast(text, { action: { label: t("common-undo"), run: () => void core.undoQueue(undo) } });
      }
    }
  });
  void core.playback().then((now) => take(now));
  // One that was restored before the page listened is asked for.
  void phone.queue().then((queue) => queue && !told && setQueue(queue)).catch(() => {});
}
