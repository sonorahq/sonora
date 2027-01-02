// The sheets a long press or the three dots raise. Each asks what the account can do first, so it
// offers nothing that would fail.
import { createResource, createSignal, For, onMount, Show } from "solid-js";
import { phone } from "../bridge";
import { core, type ArtistRef, type Item, type ItemKind, type Origin, type Playlist, type QueuePlace, type Track } from "../core";
import { t } from "../i18n";
import { abilitiesOf } from "../state/accounts";
import { downloadChanges, downloadCollection, downloadTicks, downloadTrack, songProgress } from "../state/downloads";
import { clock } from "../state/format";
import { isLiked, isSaved, like, playlistsOf, save } from "../state/library";
import { playback, player } from "../state/player";
import { addSongs, editable } from "../state/playlists";
import { open } from "../state/router";
import { toast } from "../state/toasts";
import { playlistTrouble } from "../state/trouble";
import { savable } from "../state/saves";
import { saveCollection, saveTrack } from "./saving";
import { Button, Spinner } from "../ui/controls";
import { Cover } from "../ui/cover";
import { DownloadMark } from "../ui/download";
import { Icon } from "../ui/icon";
import { about, openPlaylist } from "../ui/rows";
import { confirm, raise, SheetRow } from "../ui/sheet";

/** Where a song was pressed, for what only makes sense there. */
export interface TrackPlace {
  /** The playlist it stands in, which the listener may change. */
  playlist?: { provider: string; id: string; name: string; changed: () => void };
  /** Its place in the queue. */
  queued?: string;
  /** When it was played, in the list of recent plays. */
  played?: { at: number; changed: () => void };
  /** The player, which adds what is about playing rather than the song. */
  player?: boolean;
}

const Head = (props: { cover: string | null; name: string; line: string; icon: string; round?: boolean }) => (
  <div class="sheet-head">
    <Cover address={props.cover} icon={props.icon} round={props.round} eager />
    <div class="grow">
      <div class="name clip">{props.name}</div>
      <div class="line dim clip">{props.line}</div>
    </div>
  </div>
);

const row = (icon: string) => <Icon name={icon} size={21} />;
const QUEUED: Record<QueuePlace, string> = { Next: "next", End: "queued", Last: "last" };

async function queueTrack(track: Track, place: QueuePlace) {
  const { count, started } = await core.queueTracks(track.provider, [track.id], place);
  if (!count) return toast(t("toast-nothing-available"), { failed: true });
  // With an empty queue it plays right away, which says enough.
  if (!started) toast(t(`toast-${QUEUED[place]}-track`, { name: track.name }));
}

function goToArtist(provider: string, artists: ArtistRef[]) {
  const known = artists.filter((artist) => artist.id);
  const go = (artist: ArtistRef) => open({ at: "artist", provider, id: artist.id!, name: artist.name });
  if (known.length === 1) return go(known[0]);
  raise((sheet) => (
    <>
      <h2 class="sheet-title">{t("mobile-sheet-artists")}</h2>
      <For each={known}>
        {(artist) => <SheetRow icon={row("user-round")} label={artist.name} onClick={() => { sheet.close(); go(artist); }} />}
      </For>
    </>
  ));
}

async function share(provider: string, kind: ItemKind, id: string, universal: boolean) {
  try {
    await phone.share(await core.shareLink(provider, kind, id, universal));
  } catch {
    toast(t(universal ? "toast-universal-link-failed" : "toast-share-failed"), { failed: true });
  }
}

/** The rows that hand out a link, for whatever has one. */
function ShareRows(props: { provider: string; kind: ItemKind; id: string; close: () => void }) {
  const [ways] = createResource(() => core.shareWays(props.provider, props.kind, props.id));
  const go = (universal: boolean) => {
    props.close();
    void share(props.provider, props.kind, props.id, universal);
  };
  return (
    <>
      <Show when={ways()?.page || ways()?.onRequest}>
        <SheetRow icon={row("upload")} label={t("mobile-share")} onClick={() => go(false)} />
      </Show>
      <Show when={ways()?.universal}>
        <SheetRow icon={row("link")} label={t("mobile-share-universal")} detail={t("menu-copy-link-universal-hint")} onClick={() => go(true)} />
      </Show>
    </>
  );
}

export function trackMenu(track: Track, place: TrackPlace = {}) {
  raise((sheet) => {
    const then = (run: () => unknown) => () => {
      sheet.close();
      void run();
    };
    const download = songProgress(track.provider, track.id);
    const [inside] = createResource(downloadChanges, () => core.trackDownload(track.provider, track.id));
    const [offers] = createResource(() => core.offersDownloads(track.provider));
    const list = place.playlist;
    const abilities = abilitiesOf(track.provider);
    return (
      <>
        <Head cover={track.cover} name={track.name} line={track.artists} icon="music" />
        <SheetRow
          icon={<Icon name={isLiked(track) ? "heart-filled" : "heart"} size={21} class={isLiked(track) ? "liked" : ""} />}
          label={t(isLiked(track) ? "menu-remove-from-library" : "menu-add-to-library")}
          onClick={then(() => like(track))}
        />
        <Show when={abilities()?.playlists}>
          <SheetRow icon={row("list-plus")} label={t("menu-add-to-playlist", { count: 1 })} onClick={then(() => addToPlaylist([track]))} />
        </Show>
        <Show when={place.player}>
          <SheetRow icon={row("moon")} label={t("settings-sleep")} detail={sleepLine()} onClick={then(sleepMenu)} />
        </Show>
        <Show when={!place.player && !place.queued}>
          <SheetRow icon={row("list-start")} label={t("menu-play-next", { count: 1 })} onClick={then(() => queueTrack(track, "Next"))} />
          <SheetRow icon={row("list-end")} label={t("menu-add-to-queue", { count: 1 })} onClick={then(() => queueTrack(track, "End"))} />
        </Show>
        <Show when={abilities()?.radio}>
          <SheetRow icon={row("radio")} label={t("menu-start-radio")} onClick={then(() => player.radio(track))} />
        </Show>
        <Show when={offers()}>
          <Show when={!inside()} fallback={
            <SheetRow icon={<DownloadMark progress={download()} size={21} />} label={t(inside() === "Done" ? "menu-remove-download" : "downloads-cancel")} onClick={then(() => core.removeDownloadedTracks(track.provider, [track.id]))} />
          }>
            <SheetRow icon={<DownloadMark progress={null} size={21} />} label={t("menu-download")} onClick={then(() => downloadTrack(track))} />
          </Show>
        </Show>
        <Show when={savable(track.provider)}>
          <SheetRow icon={row("smartphone")} label={t("mobile-save")} onClick={then(() => saveTrack(track))} />
        </Show>
        <Show when={track.albumId}>
          <SheetRow icon={row("disc-3")} label={t("menu-go-to-album")} detail={track.album} onClick={then(() =>
            open({ at: "album", provider: track.provider, id: track.albumId!, name: track.album, cover: track.cover }))} />
        </Show>
        <Show when={track.artistRefs.some((artist) => artist.id)}>
          <SheetRow icon={row("user-round")} label={t("menu-go-to-artist")} onClick={then(() => goToArtist(track.provider, track.artistRefs))} />
        </Show>
        <SheetRow icon={row("info")} label={t("menu-view-details")} onClick={then(() =>
          open({ at: "song", provider: track.provider, id: track.id, name: track.name, cover: track.cover }))} />
        <ShareRows provider={track.provider} kind="Track" id={track.id} close={sheet.close} />
        <Show when={list}>
          <SheetRow danger icon={row("trash-2")} label={t("menu-remove-tracks-from-playlist", { count: 1 })} onClick={then(async () => {
            try {
              await core.removeFromPlaylist(list!.provider, list!.id, [track.id]);
              toast(t("toast-track-removed", { name: list!.name }));
              list!.changed();
            } catch (error) {
              toast(playlistTrouble(error), { failed: true });
            }
          })} />
        </Show>
        <Show when={place.queued}>
          <SheetRow danger icon={row("x")} label={t("menu-remove-from-queue")} onClick={then(() => core.removeQueued(place.queued!))} />
        </Show>
        <Show when={place.played}>
          <SheetRow danger icon={row("trash-2")} label={t("menu-remove-tracks-from-history", { count: 1 })} onClick={then(async () => {
            await core.removePlay(track.provider, track.id, place.played!.at).then(place.played!.changed)
              .catch(() => toast(t("toast-history-remove-failed"), { failed: true }));
          })} />
        </Show>
      </>
    );
  });
}

/** The menu of anything that is no song. */
export function itemMenu(item: Item, changed?: () => void) {
  if ("Track" in item) return trackMenu(item.Track.track);
  const found =
    "Album" in item ? { kind: "Album" as const, one: item.Album.album }
    : "Playlist" in item ? { kind: "Playlist" as const, one: item.Playlist.playlist }
    : "Artist" in item ? { kind: "Artist" as const, one: item.Artist.artist }
    : null;
  if (!found) return;
  const { kind, one } = found;
  const { provider, id, name } = one;
  const origin: Origin = { kind, id, name };
  const shown = about(item);
  const lower = kind.toLowerCase();

  raise((sheet) => {
    const then = (run: () => unknown) => () => {
      sheet.close();
      void run();
    };
    const [download] = createResource(downloadTicks, () =>
      kind === "Artist" ? null : core.collectionDownload(provider, kind, id));
    const [offers] = createResource(() => core.offersDownloads(provider));
    const abilities = abilitiesOf(provider);
    const play = (shuffled: boolean) =>
      core.playCollection(provider, origin, shuffled).catch(() => toast(t("toast-nothing-available"), { failed: true }));
    const queue = (place: QueuePlace) => core.queueCollection(provider, origin, place)
      .then(({ count, started }) => {
        if (!count) toast(t("toast-nothing-available"), { failed: true });
        else if (!started) toast(t(`toast-${QUEUED[place]}-${lower}`));
      })
      .catch(() => toast(t("toast-queue-failed"), { failed: true }));
    const listed = "Playlist" in item ? item.Playlist.playlist : null;
    const own = listed?.owned ? listed : null;
    const savedLabel = () => kind === "Playlist"
      ? t(isSaved(provider, kind, id) ? "menu-remove-playlist-from-library" : "menu-add-playlist-to-library")
      : t(isSaved(provider, kind, id) ? "menu-remove-from-library" : "menu-add-to-library");
    return (
      <>
        <Head cover={shown.cover} name={name} line={shown.line} icon={shown.icon} round={shown.round} />
        <SheetRow icon={row("play-filled")} label={t(`menu-play-${lower}`)} onClick={then(() => play(false))} />
        <SheetRow icon={row("shuffle")} label={t("player-shuffle")} onClick={then(() => play(true))} />
        <SheetRow icon={row("list-start")} label={t("menu-play-next", { count: 1 })} onClick={then(() => queue("Next"))} />
        <SheetRow icon={row("list-end")} label={t("menu-add-to-queue", { count: 1 })} onClick={then(() => queue("End"))} />
        <Show when={!own}>
          <SheetRow icon={<Icon name={isSaved(provider, kind, id) ? "heart-filled" : "heart"} size={21} class={isSaved(provider, kind, id) ? "liked" : ""} />}
            label={savedLabel()} onClick={then(() => save(provider, kind, id, name))} />
        </Show>
        <Show when={kind !== "Artist" && abilities()?.playlists}>
          <SheetRow icon={row("list-plus")} label={t("menu-add-to-playlist", { count: 1 })} onClick={then(async () => {
            const tracks = kind === "Album" ? (await core.album(provider, id)).tracks : await core.playlistTracks(provider, id);
            addToPlaylist(tracks);
          })} />
        </Show>
        <Show when={abilities()?.radio}>
          <SheetRow icon={row("radio")} label={t("menu-start-radio")} onClick={then(() => core.startCollectionRadio(provider, origin)
            .catch(() => toast(t("toast-radio-failed", { name }), { failed: true })))} />
        </Show>
        <Show when={offers() && kind !== "Artist"}>
          <Show when={!download()} fallback={
            <SheetRow icon={<DownloadMark progress={{ state: download()!.state, share: download()!.share }} size={21} />} label={t(download()!.state === "Done" ? "menu-remove-download" : "downloads-cancel")} onClick={then(() =>
              core.removeDownloadedCollection(provider, kind as "Album", id))} />
          }>
            <SheetRow icon={<DownloadMark progress={null} size={21} />} label={t("menu-download")} onClick={then(() => downloadCollection(provider, kind as "Album", id, name))} />
          </Show>
        </Show>
        <Show when={kind !== "Artist" && savable(provider)}>
          <SheetRow icon={row("smartphone")} label={t("mobile-save")} onClick={then(() => saveCollection(provider, kind as "Album", id, name, one.cover))} />
        </Show>
        <Show when={"Album" in item && item.Album.album.artistRefs.some((artist) => artist.id)}>
          <SheetRow icon={row("user-round")} label={t("menu-go-to-artist")} onClick={then(() =>
            "Album" in item && goToArtist(provider, item.Album.album.artistRefs))} />
        </Show>
        <ShareRows provider={provider} kind={kind} id={id} close={sheet.close} />
        <Show when={listed && editable(listed)}>
          <SheetRow icon={row("pencil")} label={t("playlist-edit-title")} onClick={then(() => open({ at: "edit-playlist", provider, id, seed: listed! }))} />
        </Show>
        <Show when={own?.rights.visibility}>
          <SheetRow icon={row(own!.public ? "lock" : "users-round")} label={t(own!.public ? "menu-make-playlist-private" : "menu-make-playlist-public")}
            onClick={then(() => core.setPlaylistPublic(provider, id, !own!.public)
              .then(() => { toast(t("toast-playlist-visibility")); changed?.(); })
              .catch((error) => toast(playlistTrouble(error), { failed: true })))} />
        </Show>
        <Show when={own?.rights.edit}>
          <SheetRow danger icon={row("trash-2")} label={t("playlist-delete-title")} onClick={then(() =>
            confirm(t("playlist-delete-title"), t("confirm-delete-named", { name }), t("common-delete"), () =>
              void core.deletePlaylist(provider, id)
                .then(() => toast(t("toast-playlist-deleted")))
                .catch((error) => toast(playlistTrouble(error), { failed: true }))))} />
        </Show>
      </>
    );
  });
}

function addToPlaylist(tracks: Track[]) {
  if (!tracks.length) return;
  const { provider } = tracks[0];
  const ids = tracks.map((track) => track.id);
  const add = async (playlist: Playlist) => {
    try {
      await addSongs(provider, playlist.id, ids);
      toast(t("toast-track-added", { name: playlist.name }));
    } catch (error) {
      toast(playlistTrouble(error), { failed: true });
    }
  };
  raise((sheet) => {
    const choose = async (playlist: Playlist) => {
      sheet.close();
      const held = await core.playlistHolds(provider, playlist.id, ids).catch(() => []);
      if (held.length < ids.length) return add(playlist);
      confirm(t("playlist-again-title"), t("playlist-again-confirm", { name: playlist.name }), t("playlist-again-add"), () => void add(playlist));
    };
    return (
      <>
        <h2 class="sheet-title">{t("menu-add-to-playlist", { count: tracks.length })}</h2>
        <SheetRow icon={<span class="sheet-tile"><Icon name="plus" size={22} /></span>} label={t("menu-new-playlist")}
          onClick={() => { sheet.close(); newPlaylist(provider, ids); }} />
        <For each={playlistsOf(provider).filter((playlist) => playlist.provider === provider && playlist.rights.songs)}>
          {(playlist) => (
            <SheetRow icon={<span class="sheet-tile"><Cover address={playlist.cover} icon="list-music" /></span>} label={playlist.name}
              detail={t("count-tracks", { count: playlist.trackCount })} onClick={() => void choose(playlist)} />
          )}
        </For>
      </>
    );
  });
}

/** A sheet with one line to type, which stays above the keyboard. */
function ask(title: string, hint: string, action: string, value: string, done: (text: string) => Promise<void>) {
  raise((sheet) => {
    const [text, setText] = createSignal(value);
    const [busy, setBusy] = createSignal(false);
    let input!: HTMLInputElement;
    onMount(() => setTimeout(() => input.focus(), 320));
    const go = async (event: Event) => {
      event.preventDefault();
      if (!text().trim() || busy()) return;
      setBusy(true);
      try {
        await done(text().trim());
        sheet.close();
      } catch (error) {
        toast(playlistTrouble(error), { failed: true });
        setBusy(false);
      }
    };
    return (
      <form class="sheet-form" onSubmit={go}>
        <h2>{title}</h2>
        <label class="field"><input ref={input} value={text()} placeholder={hint} aria-label={hint} enterkeyhint="done" onInput={(event) => setText(event.currentTarget.value)} /></label>
        <button class="button primary press" disabled={!text().trim() || busy()}>{action}</button>
      </form>
    );
  });
}

export function newPlaylist(provider: string, ids: string[] = []) {
  ask(t("playlist-create-title"), t("playlist-name-placeholder"), t("common-save"), "", async (name) => {
    const made = await core.createPlaylist(provider, name, ids);
    toast(t("toast-playlist-created"));
    if (!ids.length) openPlaylist(made);
  });
}

function sleepLine(): string | undefined {
  const sleep = playback.sleep;
  if (!sleep) return undefined;
  if (sleep === "EndOfTrack") return t("settings-sleep-end-of-track");
  return t("mobile-dialog-sleep-left", { minutes: Math.max(1, Math.ceil((sleep.At.millis - Date.now()) / 60000)) });
}

function sleepMenu() {
  raise((sheet) => {
    const then = (run: () => unknown) => () => { sheet.close(); void run(); };
    return (
      <>
        <h2 class="sheet-title">{t("settings-sleep")}</h2>
        <Show when={playback.sleep}>
          <SheetRow icon={row("x")} label={t("settings-sleep-off")} detail={sleepLine()} onClick={then(player.cancelSleep)} />
        </Show>
        <For each={[5, 15, 30, 45, 60]}>
          {(minutes) => <SheetRow icon={row("clock")} label={t("settings-sleep-minutes", { count: minutes })} onClick={then(() => player.sleepAfter(minutes))} />}
        </For>
        <SheetRow icon={row("music-2")} label={t("settings-sleep-end-of-track")} detail={clock(playback.durationMs)} onClick={then(player.sleepAtEnd)} />
      </>
    );
  });
}

/** Where the music plays: this phone, or another device of the listener's Sonora account. */
export function deviceMenu() {
  raise((sheet) => {
    const [rows] = createResource(() => core.deviceRows());
    const icons: Record<string, string> = { Phone: "smartphone", Tablet: "tablet", Computer: "monitor", Tv: "tv", Speaker: "speaker" };
    return (
      <>
        <h2 class="sheet-title">{t("player-devices")}</h2>
        <Show when={rows()} fallback={<div class="middle"><Spinner /></div>}>
          <For each={rows()} fallback={
            <div class="sheet-form">
              <p class="dim">{t("onboarding-account-devices")}</p>
              <Button label={t("onboarding-account-title")} onClick={() => { sheet.close(); open({ at: "setting", page: "sonora" }); }} />
            </div>
          }>
            {(device) => (
              <SheetRow icon={row(icons[String(device.kind)] ?? "monitor-speaker")} label={device.name} disabled={!device.reachable}
                detail={device.pending ? t("devices-connecting") : device.current ? t("devices-playing") : undefined}
                end={<Show when={device.current}><Icon name="check" size={20} /></Show>}
                onClick={() => { sheet.close(); void player.device(device.id); }} />
            )}
          </For>
        </Show>
      </>
    );
  });
}
