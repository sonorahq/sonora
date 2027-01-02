import { createEffect, createSignal, For, onCleanup, onMount, Show, type JSX } from "solid-js";
import type { Item, Origin, Playlist, Track } from "../core";
import { t } from "../i18n";
import { playlistLine, releaseKind } from "../state/format";
import { isLiked } from "../state/library";
import { isCurrent, playback, player } from "../state/player";
import { songProgress } from "../state/downloads";
import { open } from "../state/router";
import { itemMenu, trackMenu, type TrackPlace } from "../shell/menus";
import { Cover } from "./cover";
import { IconButton } from "./controls";
import { DownloadMark } from "./download";
import { hold } from "./gesture";
import { Icon } from "./icon";

/** The bars that move beside the song that plays. */
export const Equalizer = () => (
  <span class="bars" classList={{ still: playback.status !== "Playing" }} aria-hidden="true"><i /><i /><i /></span>
);

/** A song of a list. A tap plays it, and a long press or the dots open its menu. */
export function TrackRow(props: {
  track: Track; onPlay: () => void; place?: TrackPlace;
  /** Shown in place of the cover, as in an album whose songs share one. */
  number?: number;
  /** In place of the artists. */
  detail?: string;
  end?: JSX.Element;
}) {
  const menu = () => trackMenu(props.track, props.place);
  const current = () => isCurrent(props.track);
  const download = songProgress(props.track.provider, props.track.id);
  const line = () => props.detail ?? props.track.artists;
  return (
    <div
      class="row"
      classList={{ current: current(), off: !props.track.playable }}
      role="button"
      tabindex="0"
      aria-label={t("track-row-name", { title: props.track.name, artists: props.track.artists })}
      aria-current={current() || undefined}
      ref={(element) => hold(element, menu)}
      onClick={() => props.track.playable && props.onPlay()}
      onKeyDown={(event) => event.key === "Enter" && event.target === event.currentTarget && props.track.playable && props.onPlay()}
    >
      <Show when={props.number !== undefined} fallback={
        <div class="thumb">
          <Cover address={props.track.cover} />
          <Show when={current()}><div class="thumb-veil"><Equalizer /></div></Show>
        </div>
      }>
        <span class="index dim"><Show when={current()} fallback={props.number}><Equalizer /></Show></span>
      </Show>
      <div class="grow">
        <div class="name clip">{props.track.name}</div>
        <div class="line dim clip">
          <Show when={props.track.explicit}><Icon name="explicit" size={14} class="filled" /></Show>
          {line()}
        </div>
      </div>
      <Show when={download()}><DownloadMark progress={download()} size={18} named /></Show>
      <Show when={isLiked(props.track)}><Icon name="heart-filled" size={15} class="liked" /></Show>
      {props.end ?? <IconButton icon="ellipsis" size={20} label={t("common-more")} onClick={menu} class="dim" />}
    </div>
  );
}

/** The height of a row, which has to agree with `--row`. */
const ROW = 60;

/** The songs of a list, of which only those near the screen are drawn. */
export function TrackList(props: {
  tracks: Track[]; origin?: Origin | null; numbered?: boolean; place?: (track: Track) => TrackPlace;
  detail?: (track: Track) => string;
}) {
  return (
    <Rows each={props.tracks} height={ROW}>
      {(track, index) => (
        <TrackRow
          track={track}
          number={props.numbered ? track.trackNumber || index + 1 : undefined}
          detail={props.detail?.(track)}
          place={props.place?.(track)}
          onPlay={() => void player.play(props.tracks, index, props.origin ?? null)}
        />
      )}
    </Rows>
  );
}

/** Rows of one height in a page that scrolls. A short list is drawn whole. */
export function Rows<T extends object>(props: {
  each: T[]; height: number;
  /** A row that stays drawn wherever the page is scrolled, as one that is carried. */
  held?: number;
  children: (item: T, index: number) => JSX.Element;
}) {
  let root!: HTMLDivElement;
  const [range, setRange] = createSignal({ from: 0, to: 40 }, {
    equals: (a, b) => a.from === b.from && a.to === b.to,
  });
  onMount(() => {
    const scroller = root.closest<HTMLElement>("[data-scroller], .sheet-body");
    if (!scroller) return;
    let due = 0;
    const look = () => {
      due = 0;
      const above = scroller.getBoundingClientRect().top - root.getBoundingClientRect().top;
      const step = 8;
      const from = Math.max(0, Math.floor(above / props.height / step) * step - step);
      setRange({ from, to: from + Math.ceil(scroller.clientHeight / props.height / step) * step + step * 3 });
    };
    const ask = () => (due ||= requestAnimationFrame(look));
    scroller.addEventListener("scroll", ask, { passive: true });
    createEffect(() => {
      props.each.length;
      ask();
    });
    onCleanup(() => {
      cancelAnimationFrame(due);
      scroller.removeEventListener("scroll", ask);
    });
  });
  const drawn = () => {
    const rows = props.each.slice(range().from, range().to).map((item, at) => ({ item, index: range().from + at }));
    const held = props.held;
    if (held !== undefined && props.each[held] && (held < range().from || held >= range().to)) rows.push({ item: props.each[held], index: held });
    return rows;
  };
  // Rows are kept by the thing they show, so a scroll draws only those that came in.
  const kept = new WeakMap<T, Map<number, { item: T; index: number }>>();
  const steady = () => drawn().map((row) => {
    const places = kept.get(row.item) ?? kept.set(row.item, new Map()).get(row.item)!;
    return places.get(row.index) ?? places.set(row.index, row).get(row.index)!;
  });
  return (
    <div class="rows" role="list" ref={root} style={{ height: `${props.each.length * props.height}px` }}>
      <For each={steady()}>
        {(row) => (
          <div
            class="rows-row"
            role="listitem"
            aria-posinset={row.index + 1}
            aria-setsize={props.each.length}
            style={{ transform: `translateY(${row.index * props.height}px)`, height: `${props.height}px` }}
          >
            {props.children(row.item, row.index)}
          </div>
        )}
      </For>
    </div>
  );
}

/** What a card or a row says about an item, whichever kind it is. */
export function about(item: Item): { name: string; line: string; cover: string | null; icon: string; round: boolean; id: string } {
  if ("Track" in item) return { ...pick(item.Track.track), line: item.Track.track.artists, icon: "music", round: false };
  if ("Album" in item) {
    const album = item.Album.album;
    return { ...pick(album), line: album.artists || releaseKind(album.kind), icon: "disc-3", round: false };
  }
  if ("Playlist" in item) return { ...pick(item.Playlist.playlist), line: playlistLine(item.Playlist.playlist), icon: "list-music", round: false };
  if ("Artist" in item) return { ...pick(item.Artist.artist), line: t("kind-artist"), icon: "user-round", round: true };
  if ("Genre" in item) return { ...pick(item.Genre.genre), line: "", icon: "layout-grid", round: false };
  if ("Station" in item) return { ...pick(item.Station.station), line: t("kind-provider-station"), icon: "radio", round: false };
  return { ...pick(item.Account.account), line: t("user-eyebrow"), icon: "user-round", round: true };
}
const pick = (one: { id: string; name: string; cover: string | null }) => ({ id: one.id, name: one.name, cover: one.cover });

/** Opens an item's page, or plays what has none. */
export function openItem(item: Item) {
  if ("Track" in item) return void player.radio(item.Track.track);
  if ("Album" in item) return openAt("album", item.Album.album);
  if ("Playlist" in item) return openPlaylist(item.Playlist.playlist);
  if ("Artist" in item) return openAt("artist", item.Artist.artist);
  if ("Account" in item) return openAt("user", item.Account.account);
  if ("Genre" in item) {
    const { provider, id, name } = item.Genre.genre;
    return open({ at: "browse", provider, page: { Genre: { id, title: name } }, name });
  }
  const { provider, id, name } = item.Station.station;
  void import("../core").then(({ core }) => core.startCollectionRadio(provider, { kind: "Station", id, name }));
}
const openAt = (at: "album" | "artist" | "user", one: { provider: string; id: string; name: string; cover: string | null }) =>
  open({ at, provider: one.provider, id: one.id, name: one.name, cover: one.cover });
export const openPlaylist = (playlist: Playlist) =>
  open({ at: "playlist", provider: playlist.provider, id: playlist.id, name: playlist.name, cover: playlist.cover, seed: playlist });

/** A cover with a name under it, as shelves and grids hold them. */
export function Card(props: { item: Item; onOpen?: () => void; detail?: string }) {
  const shown = () => about(props.item);
  return (
    <button
      class="card press"
      classList={{ centred: shown().round }}
      ref={(element) => hold(element, () => itemMenu(props.item))}
      onClick={() => (props.onOpen ?? (() => openItem(props.item)))()}
    >
      <Cover address={shown().cover} icon={shown().icon} round={shown().round} />
      <span class="name two-lines">{shown().name}</span>
      <Show when={props.detail ?? shown().line}><span class="line dim clip">{props.detail ?? shown().line}</span></Show>
    </button>
  );
}

/** An item as a row, for lists that mix kinds. */
export function ItemRow(props: { item: Item; onOpen?: () => void; end?: JSX.Element; detail?: string }) {
  const shown = () => about(props.item);
  return (
    <button class="row" ref={(element) => hold(element, () => itemMenu(props.item))} onClick={() => (props.onOpen ?? (() => openItem(props.item)))()}>
      <div class="thumb"><Cover address={shown().cover} icon={shown().icon} round={shown().round} /></div>
      <div class="grow">
        <div class="name clip">{shown().name}</div>
        <div class="line dim clip">{props.detail ?? shown().line}</div>
      </div>
      {props.end ?? <Icon name="chevron-right" size={18} class="dim" />}
    </button>
  );
}

/** A titled row of cards that scrolls sideways. */
export function Shelf(props: { title: string; items: Item[]; onMore?: () => void; detail?: (item: Item) => string | undefined }) {
  return (
    <Show when={props.items.length}>
      <section class="shelf">
        <ShelfTitle title={props.title} onMore={props.onMore} />
        <div class="shelf-cards"><For each={props.items}>{(item) => <Card item={item} detail={props.detail?.(item)} />}</For></div>
      </section>
    </Show>
  );
}

/** Songs in columns of a few, which scroll sideways. A tap plays one and what goes with it. */
export function SongShelf(props: { title: string; tracks: Track[] }) {
  return (
    <section class="shelf">
      <ShelfTitle title={props.title} onPlay={() => void player.play(props.tracks, 0, null)} />
      <div class="shelf-songs">
        <For each={props.tracks}>{(track) => <TrackRow track={track} onPlay={() => void player.radio(track)} />}</For>
      </div>
    </section>
  );
}

export const ShelfTitle = (props: { title: string; onMore?: () => void; onPlay?: () => void }) => (
  <div class="shelf-title">
    <h2 class="clip">{props.title}</h2>
    <Show when={props.onPlay}>
      <button class="chip press" onClick={props.onPlay}><Icon name="play-filled" size={13} />{t("common-play")}</button>
    </Show>
    <Show when={props.onMore}>
      <button class="more dim press" onClick={props.onMore}>{t("common-show-all")}</button>
    </Show>
  </div>
);
