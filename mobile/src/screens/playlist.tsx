import { createEffect, createMemo, createResource, createSignal, on, Show } from "solid-js";
import { core, type Arrangement, type Origin, type Playlist as Model, type Track } from "../core";
import { t } from "../i18n";
import { itemMenu } from "../shell/menus";
import { runtime } from "../state/format";
import { isSaved, save, WHOLE } from "../state/library";
import { player } from "../state/player";
import { editable, edits } from "../state/playlists";
import { open } from "../state/router";
import { PlayActions } from "../ui/actions";
import { Empty, IconButton, ListTools, Loading, Trouble } from "../ui/controls";
import { Hero } from "../ui/hero";
import { Page } from "../ui/page";
import { TrackList } from "../ui/rows";
import { DownloadButton, type Opened } from "./album";
import { arrange } from "./library";
import { Suggestions } from "./suggestions";

export function Playlist(props: Opened) {
  const [wanted, setWanted] = createSignal<Arrangement>(WHOLE);
  const [sought, setSought] = createSignal("");
  /** Counts the reads that may have brought songs, each of which the list is asked for again. */
  const [steps, setSteps] = createSignal(0);
  const step = () => setSteps((count) => count + 1);

  // The copy on the disk comes first, then the first page of the service, then the rest of it.
  const [read, { refetch }] = createResource(async () => {
    await core.recallPlaylist(props.provider, props.id).then((there) => there && step()).catch(() => {});
    const first = await core.playlist(props.provider, props.id);
    step();
    void core.finishPlaylist(props.provider, props.id).then(step).catch(() => {});
    return first;
  });
  const [songs] = createResource(() => [steps(), wanted()] as const, async ([step, wanted]) =>
    step ? core.playlistRows(props.provider, props.id, wanted).catch(() => null) : null);
  const [kept] = createResource(steps, () => core.keptPlaylist(props.provider, props.id, WHOLE));
  const playlist = (): Model | undefined => (read.error ? undefined : read.latest?.playlist) ?? kept.latest?.playlist ?? props.seed;

  const all = createMemo<Track[] | undefined>(() => songs.latest?.rows ?? (read.error ? undefined : read.latest?.tracks));
  const shown = createMemo(() => {
    const query = sought().trim().toLocaleLowerCase();
    return (all() ?? []).filter((one) => !query || [one.name, one.artists, one.album].some((text) => text.toLocaleLowerCase().includes(query)));
  });
  const origin = (): Origin => ({ kind: "Playlist", id: props.id, name: playlist()?.name ?? props.name ?? "" });
  /** Every song that is known to be in it, those a filter hides included. */
  const held = () => [...new Set([all(), kept.latest?.songs?.rows, read.error ? undefined : read.latest?.tracks].flatMap((songs) => songs ?? []).map((song) => song.id))];
  const again = () => void refetch();
  createEffect(on(edits, again, { defer: true }));
  const place = () => playlist()?.rights.songs
    ? { playlist: { provider: props.provider, id: props.id, name: playlist()!.name, changed: again } } : {};

  return (
    <Page title={playlist()?.name ?? props.name ?? ""} hero={
      <Hero cover={playlist()?.cover ?? props.cover} icon="list-music" title={playlist()?.name ?? props.name ?? ""} lines={
        <>
          <Show when={playlist()?.owner}>
            <p class="names"><button disabled={!playlist()!.ownerId} onClick={() => open({ at: "user", provider: props.provider, id: playlist()!.ownerId!, name: playlist()!.owner })}>{playlist()!.owner}</button></p>
          </Show>
          <p class="small">{playlist() ? t("count-songs", { count: Math.max(playlist()!.trackCount, all()?.length ?? 0) }) : "\u00a0"}<Show when={all()?.length}> · {runtime(all()!)}</Show></p>
        </>
      } actions={
        <PlayActions disabled={!shown().length} onPlay={() => void player.playAll(shown(), false, origin())} onShuffle={() => void player.playAll(shown(), true, origin())}>
          <Show when={playlist() && !playlist()!.owned}>
            <IconButton icon={isSaved(props.provider, "Playlist", props.id) ? "heart-filled" : "heart"} class={isSaved(props.provider, "Playlist", props.id) ? "liked" : ""}
              label={t(isSaved(props.provider, "Playlist", props.id) ? "menu-remove-playlist-from-library" : "menu-add-playlist-to-library")}
              onClick={() => void save(props.provider, "Playlist", props.id, playlist()!.name)} />
          </Show>
          <Show when={playlist() && editable(playlist()!)}>
            <IconButton icon="pencil" label={t("playlist-edit-title")} onClick={() => open({ at: "edit-playlist", provider: props.provider, id: props.id, seed: playlist()! })} />
          </Show>
          <DownloadButton provider={props.provider} kind="Playlist" id={props.id} name={playlist()?.name ?? ""} cover={playlist()?.cover ?? null} />
        </PlayActions>
      } />
    } end={<Show when={playlist()}><IconButton icon="ellipsis" label={t("common-more")} class="disc" onClick={() => itemMenu({ Playlist: { playlist: playlist()! } }, again)} /></Show>}>
      <Show when={all()} fallback={<Show when={read.error} fallback={<Loading />}><Trouble error={read.error} retry={again} /></Show>}>
        <ListTools value={sought()} placeholder={t("common-search")} onInput={setSought}>
          <Show when={songs.latest}><IconButton icon="arrow-up-down" size={20} on={wanted().sorting !== null} label={t("tool-sort")} onClick={() => arrange(songs.latest!.state, wanted, setWanted)} /></Show>
        </ListTools>
        <Show when={shown().length} fallback={<Empty icon="list-music" text={t("library-no-matches")} />}>
          <TrackList tracks={shown()} origin={origin()} place={place} />
        </Show>
        <Show when={playlist()?.rights.songs && all()!.length && !sought()}>
          <Suggestions provider={props.provider} id={props.id} name={playlist()!.name} held={held} />
        </Show>
      </Show>
    </Page>
  );
}
