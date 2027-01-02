// The player: a bar above the tabs that is pulled up into a page of its own.
import { createComputed, createEffect, createMemo, createResource, createRoot, createSignal, For, Match, on, onCleanup, onMount, Show, Switch, untrack } from "solid-js";
import { core, type Track } from "../core";
import { t } from "../i18n";
import { clock } from "../state/format";
import { isLiked, like } from "../state/library";
import { neighbours, playback, player, playing, position, queue, track } from "../state/player";
import { open, playerOpen, setPlayerOpen } from "../state/router";
import { coverColor, css, toned } from "../ui/color";
import { Cover, readAhead } from "../ui/cover";
import { wash } from "../ui/wash";
import { IconButton } from "../ui/controls";
import { drag, rubber } from "../ui/gesture";
import { Icon } from "../ui/icon";
import { isDark, songColors, worn } from "../theme";
import { deviceMenu, trackMenu } from "./menus";
import { Lyrics } from "./lyrics";
import { Queue } from "./queue";

const FLICK = 0.4;
/** How many of the next covers are read ahead, for who swipes on faster than they load. */
const AHEAD = 4;

interface Seat { key: string; track: Track; seat: number }

/** The songs around the one that plays, each keyed so its element stays when the queue moves on. */
function useStrip() {
  return createMemo<Seat[]>((before = []) => {
    const now = track();
    let [last, after]: (Track | null)[] = [neighbours().before, neighbours().after];
    // The song changes a moment before the queue does. Until that has caught up the strip only moves
    // along by what it has, or the covers would be taken down and put up again within a blink.
    if (queue().current?.id !== now?.id) {
      const middle = before.find((one) => one.seat === 0)?.track ?? null;
      const from = before.find((one) => one.track.id === now?.id)?.seat;
      last = from === 1 ? middle : null;
      after = from === -1 ? middle : null;
    }
    const used = new Set<string>();
    return ([[last, -1], [now, 0], [after, 1]] as const).flatMap(([one, seat]) => {
      if (!one) return [];
      let key = `${one.provider} ${one.id}`;
      // The same song twice in a row still needs two covers.
      while (used.has(key)) key += "'";
      used.add(key);
      return [{ key, track: one, seat }];
    });
  });
}

/** Three neighbours side by side that are swiped through. A swipe past a third, or a flick, changes
 *  the song, and the strip stays where the finger left it until the queue has caught up. */
function Swiper(props: { class: string; gap: number; children: (track: () => Track) => any }) {
  let root!: HTMLDivElement;
  let band!: HTMLDivElement;
  const strip = useStrip();
  const keys = createMemo(() => strip().map((one) => one.key), [], { equals: (a, b) => a.join("\n") === b.join("\n") });
  let waiting = 0;
  let changing = 0;
  /** Which way the strip was swiped while the song it shows is not the one that plays yet. */
  let moved = 0;
  /** How far the finger has the strip, or nothing when none does. */
  let pulled: number | null = null;
  /** Whether the song that was swiped to is the same once more, so its id does not tell when it is on. */
  let twin = false;
  const width = () => root.clientWidth + props.gap;
  const place = (x: number, glide: boolean) => {
    band.style.transition = glide ? "transform 380ms var(--glide)" : "none";
    band.style.transform = `translate3d(${x}px, 0, 0)`;
  };
  // Once the next song is the one that plays, its seat is the middle. The strip jumps back by that one
  // seat unseen and goes on from there, be it in a glide or under a finger.
  const centre = () => {
    clearTimeout(waiting);
    const at = new DOMMatrix(getComputedStyle(band).transform).m41 - moved * width();
    const swiped = moved !== 0;
    moved = 0;
    twin = false;
    if (pulled !== null) return place(pulled, false);
    if (!swiped || Math.abs(at) < 1) return place(0, false);
    place(at, false);
    band.getBoundingClientRect();
    place(0, true);
  };
  createEffect(on(() => track()?.id, () => {
    // A song that ended by itself was changed already, and the swipe would skip the next one.
    clearTimeout(changing);
    change = null;
    centre();
  }, { defer: true }));
  createEffect(on(queue, () => twin && centre(), { defer: true }));
  onCleanup(() => { clearTimeout(waiting); clearTimeout(changing); });
  /** Changes the song a swipe went to, which waits for the cover to land. */
  let change: (() => void) | null = null;
  const changeNow = () => {
    clearTimeout(changing);
    const due = change;
    change = null;
    due?.();
  };

  onMount(() => onCleanup(drag(root, {
    claims: (direction) => direction === "left" || direction === "right",
    start: () => {
      clearTimeout(waiting);
      pulled = 0;
      // The next swipe starts from the song the last one went to.
      changeNow();
    },
    move: (dx) => {
      const { before, after } = neighbours();
      pulled = moved || (dx > 0 ? before : after) ? dx : rubber(dx, root.clientWidth * 0.5);
      place(moved * width() + pulled, false);
    },
    end: (dx, _, vx) => {
      pulled = null;
      const { before, after } = neighbours();
      const far = Math.abs(dx) > root.clientWidth * 0.34 || Math.abs(vx) > FLICK;
      const way = Math.abs(vx) > FLICK ? Math.sign(vx) : Math.sign(dx);
      const aim = way > 0 ? before : after;
      if (!moved && far && way === Math.sign(dx) && aim) {
        moved = way;
        change = () => {
          twin = aim.id === track()?.id && aim.provider === track()?.provider;
          void (way > 0 ? player.stepBack() : player.next());
        };
        // The song changes when the cover has landed, so nothing stutters under it.
        changing = window.setTimeout(changeNow, 260);
      }
      place(moved * width(), true);
      if (moved) waiting = window.setTimeout(() => { moved = 0; place(0, true); }, 2500);
    },
  })));

  return (
    <div class={`swiper ${props.class}`} ref={root}>
      <div class="swiper-band" ref={band}>
        <For each={keys()}>
          {(key) => {
            const one = createMemo((kept: Seat | undefined) => strip().find((one) => one.key === key) ?? kept);
            // The queue and the player each bring an object of their own for the same song.
            const song = createMemo(() => one()!.track, undefined, { equals: (a, b) => a.cover === b.cover && a.name === b.name && a.artists === b.artists });
            return (
              <div class="swiper-seat" aria-hidden={one()!.seat !== 0} style={{ transform: `translateX(calc(${one()!.seat * 100}% + ${one()!.seat * props.gap}px))` }}>
                {/* Built once, or the cover on show would be replaced as the song changes. */}
                {untrack(() => props.children(song))}
              </div>
            );
          }}
        </For>
      </div>
    </div>
  );
}

/** Calls `draw` with the position on every frame while `on` holds and a song plays. */
function everyFrame(on: () => boolean, draw: (ms: number) => void) {
  createEffect(() => {
    if (!on()) return;
    let frame = 0;
    const running = playback.status === "Playing";
    const step = () => {
      draw(position());
      if (running) frame = requestAnimationFrame(step);
    };
    // Read here as well, so a seek while paused draws the new place.
    position();
    step();
    onCleanup(() => cancelAnimationFrame(frame));
  });
}

/** How far the player is pulled up, from 0 at the bar to 1 over the whole screen. */
let pullTo: (share: number, glide: boolean) => void = () => {};
/** How long the player takes to glide into place, and a little more. */
const SETTLED = 640;
/** Whether the player covers the whole app, which then needs no drawing under it. */
export const [covering, setCovering] = createSignal(false);

function settlePull(share: number, vy: number) {
  // A quarter of the way is enough to mean it, in either direction.
  const up = Math.abs(vy) > FLICK ? vy < 0 : share > (playerOpen() ? 0.75 : 0.25);
  setPlayerOpen(up);
  pullTo(up ? 1 : 0, true);
}

export function MiniPlayer() {
  let root!: HTMLDivElement;
  let line!: HTMLElement;
  onMount(() => onCleanup(drag(root, {
    claims: (direction) => direction === "up",
    move: (_, dy) => pullTo(Math.min(1, Math.max(0, -dy / innerHeight)), false),
    end: (_, dy, __, vy) => settlePull(-dy / innerHeight, vy),
  })));
  everyFrame(() => !playerOpen(), (ms) => {
    line.style.transform = `scaleX(${playback.durationMs ? ms / playback.durationMs : 0})`;
  });
  return (
    <div class="mini" ref={root} onClick={() => setPlayerOpen(true)}>
      <i class="mini-line" ref={line} />
      <Swiper class="mini-swiper" gap={0}>
        {(one) => (
          <button class="mini-song" aria-label={`${t("mobile-player-open")}: ${t("track-row-name", { title: one().name, artists: one().artists })}`}>
            <Cover address={one().cover} eager />
            <span class="grow">
              <span class="name clip block">{one().name}</span>
              <span class="line dim clip block">{playback.away ? playback.away.name : one().artists}</span>
            </span>
          </button>
        )}
      </Swiper>
      <IconButton icon={isLiked(track()!) ? "heart-filled" : "heart"} size={21} class={isLiked(track()!) ? "liked" : ""}
        label={t(isLiked(track()!) ? "menu-remove-from-library" : "menu-add-to-library")} onClick={() => void like(track()!)} />
      <PlayButton size={25} />
    </div>
  );
}

/** Whether the song has been loading long enough to say so. Most start at once, and a spinner that
 *  comes and goes within a blink only flickers. */
const slow = (() => {
  const [slow, setSlow] = createSignal(false);
  createRoot(() => createComputed(() => {
    setSlow(false);
    if (playback.status !== "Loading") return;
    const wait = setTimeout(() => setSlow(true), 400);
    onCleanup(() => clearTimeout(wait));
  }));
  return slow;
})();

const PlayButton = (props: { size: number; class?: string }) => (
  <Show when={!slow()} fallback={
    <IconButton class={props.class} icon="loader-circle" size={props.size} label={t("play-pause")} onClick={() => void player.toggle()} />
  }>
    <IconButton class={props.class} icon={playing() ? "pause-filled" : "play-filled"} size={props.size}
      label={t(playing() ? "play-pause" : "common-play")} onClick={() => void player.toggle()} />
  </Show>
);

type Face = "cover" | "lyrics" | "queue";

export function FullPlayer() {
  let root!: HTMLDivElement;
  let veil!: HTMLDivElement;
  const [face, setFace] = createSignal<Face>("cover");
  /** Whether any of the player shows, without which it draws nothing. */
  const [awake, setAwake] = createSignal(false);
  let sleep = 0;

  pullTo = (share, glide) => {
    clearTimeout(sleep);
    setAwake(true);
    setCovering(false);
    const how = glide ? "var(--glide-time) var(--glide)" : "0s";
    root.style.transition = `transform ${how}, var(--color-glide)`;
    veil.style.transition = `opacity ${how}`;
    veil.style.opacity = String(share);
    root.style.transform = `translate3d(0, ${(1 - share) * 100}%, 0)`;
    if (share === 0) sleep = window.setTimeout(() => { setAwake(false); setFace("cover"); }, SETTLED);
    if (share === 1) sleep = window.setTimeout(() => setCovering(true), SETTLED);
  };
  createEffect(on(playerOpen, (open) => {
    root.getBoundingClientRect();
    pullTo(open ? 1 : 0, true);
  }, { defer: true }));

  createEffect(() => playerOpen() && readAhead(queue().upcoming.slice(0, AHEAD).flatMap(({ track }) => track.cover ?? [])));
  // Nobody sees the page under the player, and gliding its colours as well costs every frame twice.
  createEffect(() => document.documentElement.classList.toggle("unseen", covering()));
  const pull = (element: HTMLElement, claims: () => boolean) => onCleanup(drag(element, {
    claims: (direction) => direction === "down" && claims(),
    move: (_, dy) => pullTo(1 - Math.max(0, dy) / innerHeight, false),
    end: (_, dy, __, vy) => settlePull(1 - dy / innerHeight, vy),
  }));
  // The lyrics and the queue scroll themselves, so there only the top is pulled.
  onMount(() => pull(root, () => face() === "cover"));

  const color = coverColor(() => track()?.cover);
  const tint = () => {
    const found = color.latest;
    return found ? css(isDark() ? toned(found, 0.16, 0.34) : toned(found, 0.66, 0.84)) : "var(--secondary)";
  };
  const colors = createMemo(() => songColors(color.latest));
  const flip = (to: Face) => setFace(face() === to ? "cover" : to);

  return (
    <>
    <div class="player-veil" ref={veil} />
    <div class="player" ref={root} classList={{ awake: awake() }} inert={!playerOpen()} role="dialog" aria-label={t("player-fullscreen")} style={{ ...worn(colors().colors), "--behind": colors().behind, "--tint": tint() }}>
      <Show when={track()}>
        <Ambient address={awake() ? track()!.cover : null} />
        <div class="player-top" ref={(element) => pull(element, () => true)}>
          <button class="grip" aria-label={t("mobile-player-collapse")} onClick={() => setPlayerOpen(false)}><i /></button>
          <div class="player-bar">
            <IconButton icon="chevron-down" size={26} label={t("mobile-player-collapse")} onClick={() => setPlayerOpen(false)} />
            <PlayingFrom />
            <IconButton icon="ellipsis" size={24} label={t("common-more")} onClick={() => trackMenu(track()!, { player: true })} />
          </div>
        </div>

        <div class="player-face">
          <Switch>
            <Match when={face() === "cover"}>
              <LargeCovers />
              <SongLine />
            </Match>
            <Match when={face() === "lyrics"}><Compact /><Lyrics track={track()!} /></Match>
            <Match when={face() === "queue"}><Compact /><Queue /></Match>
          </Switch>
        </div>

        <div class="player-controls">
          <Scrubber awake={awake} />
          <div class="transport">
            <IconButton icon="shuffle" size={22} on={playback.shuffle} label={t("player-shuffle")} onClick={() => void player.shuffle()} class="toggle" />
            <IconButton icon="skip-back-filled" size={30} label={t("player-previous")} onClick={() => void player.previous()} class="skip" />
            <PlayButton size={32} class="play" />
            <IconButton icon="skip-forward-filled" size={30} label={t("player-next")} onClick={() => void player.next()} disabled={!playback.hasNext} class="skip" />
            <IconButton icon={playback.repeat === "One" ? "repeat-one" : "repeat"} size={22} on={playback.repeat !== "Off"}
              label={t(playback.repeat === "One" ? "player-repeat-one" : playback.repeat === "All" ? "player-repeat-all" : "player-repeat")}
              onClick={() => void player.repeat()} class="toggle" />
          </div>
          <AlbumLine />
          <div class="player-foot">
            <IconButton icon={face() === "lyrics" ? "mic-vocal-filled" : "mic-vocal"} size={21} on={face() === "lyrics"} label={t("lyrics-title")} onClick={() => flip("lyrics")} class="toggle" />
            <button class="device press dim clip" onClick={deviceMenu}>
              <Icon name="monitor-speaker" size={18} /><span class="clip">{playback.away?.name ?? t("player-devices")}</span>
            </button>
            <IconButton icon="list-music" size={21} on={face() === "queue"} label={t("queue-title")} onClick={() => flip("queue")} class="toggle" />
          </div>
        </div>
      </Show>
    </div>
    </>
  );
}

/** The cover blurred into a wash behind the player. The next one fades in over the last, which stays
 *  until then, so nothing shows through between two songs. */
function Ambient(props: { address: string | null }) {
  const [washes, setWashes] = createSignal<HTMLCanvasElement[]>([]);
  let shown: string | null = null;
  createEffect(on(() => props.address, (address) => {
    if (!address || address === shown) return;
    void wash(address).then((canvas) => {
      if (!canvas || props.address !== address) return;
      shown = address;
      // Those below stay until this one covers them, or a quick change would show through.
      canvas.onanimationend = () => setWashes((now) => now.slice(Math.max(0, now.indexOf(canvas))));
      setWashes((before) => [...before.slice(-3), canvas]);
    });
  }));
  return (
    <div class="ambient" aria-hidden="true">
      <For each={washes()}>{(canvas) => canvas}</For>
      <i />
    </div>
  );
}

function PlayingFrom() {
  const named = () => playback.origin?.name;
  const go = () => {
    const origin = playback.origin;
    if (!origin || !track()) return;
    const provider = track()!.provider;
    const at = ({ Album: "album", Playlist: "playlist", Artist: "artist" } as const)[origin.kind as "Album"];
    if (at) open({ at, provider, id: origin.id, name: origin.name });
  };
  return (
    <button class="from" onClick={go} disabled={!named()}>
      <Show when={named()} fallback={<span class="name">{t("queue-now-playing")}</span>}>
        <span class="dim tiny">{t("mobile-playing-from")}</span>
        <span class="name clip">{playback.origin!.kind === "Radio" ? t("queue-from-radio", { name: named()! }) : named()}</span>
      </Show>
    </button>
  );
}

/** The large pictures found so far, so a cover that comes back is sharp from its first frame. */
const sharp = new Map<string, string | null>();

function LargeCovers() {
  // The large picture may take a question to the service, so it comes in over the small one.
  const Large = (props: { track: Track }) => {
    const [large] = createResource(() => (props.track.cover ? props.track : undefined), async (one) => {
      const found = await core.songCover(one.provider, one.cover!, one.albumId).catch(() => null);
      sharp.set(one.cover!, found);
      return found;
    }, { initialValue: sharp.get(props.track.cover ?? "") ?? null });
    return (
      <div class="large">
        <Cover address={props.track.cover} eager />
        <Show when={large.latest && large.latest !== props.track.cover}><Cover address={large.latest} eager class="sharp" /></Show>
      </div>
    );
  };
  return (
    <div class="stage" classList={{ resting: !playing() }}>
      <Swiper class="covers" gap={28}>{(one) => <Large track={one()} />}</Swiper>
    </div>
  );
}

const openArtist = (one: Track) => {
  const artist = one.artistRefs.find((artist) => artist.id);
  if (artist) open({ at: "artist", provider: one.provider, id: artist.id!, name: artist.name });
};

function SongLine() {
  return (
    <div class="song-line">
      {/* Keyed by the song, so the words of the next one come in instead of being swapped. */}
      <Show when={`${track()!.provider} ${track()!.id}`} keyed>
        {(_) => (
          <div class="grow arrives">
            <h1 class="clip">{track()!.name}</h1>
            <button class="artists dim clip" onClick={() => openArtist(track()!)}>{track()!.artists}</button>
          </div>
        )}
      </Show>
      <IconButton icon={isLiked(track()!) ? "heart-filled" : "heart"} size={26} class={isLiked(track()!) ? "liked" : ""}
        label={t(isLiked(track()!) ? "menu-remove-from-library" : "menu-add-to-library")} onClick={() => void like(track()!)} />
    </div>
  );
}

/** The song in one row, above its lyrics or the queue. */
const Compact = () => (
  <div class="compact">
    <Cover address={track()!.cover} eager />
    <div class="grow">
      <div class="name clip">{track()!.name}</div>
      <div class="line dim clip">{track()!.artists}</div>
    </div>
  </div>
);

function Scrubber(props: { awake: () => boolean }) {
  let root!: HTMLDivElement;
  let fill!: HTMLElement;
  let knob!: HTMLElement;
  const [held, setHeld] = createSignal<number | null>(null);
  const [shown, setShown] = createSignal(0);
  const draw = (ms: number) => {
    const share = playback.durationMs ? Math.min(1, ms / playback.durationMs) : 0;
    fill.style.transform = `scaleX(${share})`;
    // Moved as a layer: a change of `left` would lay out and paint the player on every frame.
    knob.style.transform = `translateX(${share * 100}%)`;
    setShown(Math.floor(ms / 1000) * 1000);
  };
  everyFrame(() => props.awake() && held() === null, draw);
  createEffect(() => held() !== null && draw(held()!));
  // A place in one song means nothing in the next, so a thumb still down lets go of it.
  createEffect(on(() => `${track()?.provider} ${track()?.id}`, () => setHeld(null), { defer: true }));

  const at = (x: number) => {
    const box = root.getBoundingClientRect();
    return Math.min(1, Math.max(0, (x - box.left) / box.width)) * playback.durationMs;
  };
  const step = (seconds: number) => void player.seek(Math.min(playback.durationMs, Math.max(0, position() + seconds * 1000)));
  return (
    <div class="scrubber" classList={{ held: held() !== null }}>
      <div class="scrubber-touch" ref={root} data-own-drag
        role="slider" tabindex="0" aria-label={t("mobile-seek")} aria-valuemin="0" aria-valuemax={Math.round(playback.durationMs / 1000)}
        aria-valuenow={Math.round(shown() / 1000)} aria-valuetext={clock(shown())}
        onKeyDown={(event) => event.key === "ArrowRight" ? step(5) : event.key === "ArrowLeft" && step(-5)}
        onTouchMove={(event) => event.stopPropagation()}
        onPointerDown={(event) => { root.setPointerCapture(event.pointerId); setHeld(at(event.clientX)); }}
        onPointerMove={(event) => held() !== null && setHeld(at(event.clientX))}
        onPointerUp={() => { if (held() !== null) void player.seek(held()!); setHeld(null); }}
        onPointerCancel={() => setHeld(null)}>
        <div class="track">
          <For each={playback.skipped}>
            {(part) => <i class="skipped" style={{
              left: `${(part.startMs / playback.durationMs) * 100}%`,
              width: `${((part.endMs - part.startMs) / playback.durationMs) * 100}%`,
            }} />}
          </For>
          <i class="fill" ref={fill} />
        </div>
        <span class="knob-rail" ref={knob}><i class="knob" /></span>
      </div>
      <div class="clocks dim">
        <span>{clock(shown())}</span>
        <Show when={playback.quality}><span class="quality" classList={{ lossless: playback.lossless }}>{playback.quality}</span></Show>
        <span>{t("player-time-left", { time: clock(playback.durationMs - shown()) })}</span>
      </div>
    </div>
  );
}

/** What the song is from, under the controls. */
function AlbumLine() {
  const [album] = createResource(() => track()?.albumId ? track()! : null, async (one) =>
    (await core.keptAlbum(one.provider, one.albumId!))?.detail.album ?? (await core.album(one.provider, one.albumId!).catch(() => null))?.album);
  // Nothing of the last album stands under the name of the next while that is read.
  const known = () => (album.state === "ready" ? album() : null);
  return (
    <Show when={track()!.album} fallback={<div class="album-line" />}>
      <button class="album-line press" disabled={!track()!.albumId} onClick={() =>
        open({ at: "album", provider: track()!.provider, id: track()!.albumId!, name: track()!.album, cover: track()!.cover })}>
        <span class="name clip">{track()!.album}</span>
        <span class="dim tiny clip">
          {[known()?.year || "", known()?.trackCount ? t("count-songs", { count: known()!.trackCount! }) : "", known()?.rights ?? ""].filter(Boolean).join(" · ") || "\u00a0"}
        </span>
      </button>
    </Show>
  );
}
