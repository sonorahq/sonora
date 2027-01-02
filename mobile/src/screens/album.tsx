import { createMemo, createResource, createSignal, For, Show } from "solid-js";
import { core, type AlbumDetail, type Item, type Origin, type Playlist } from "../core";
import { t } from "../i18n";
import { itemMenu } from "../shell/menus";
import { collectionProgress, downloadCollection } from "../state/downloads";
import { albumLine, runtime } from "../state/format";
import { isSaved, save } from "../state/library";
import { savable } from "../state/saves";
import { keepMenu } from "../shell/saving";
import { player } from "../state/player";
import { open } from "../state/router";
import { PlayActions } from "../ui/actions";
import { Empty, IconButton, ListTools, Loading, Trouble } from "../ui/controls";
import { DownloadMark, progressLine } from "../ui/download";
import { Hero } from "../ui/hero";
import { Page } from "../ui/page";
import { Shelf, TrackRow } from "../ui/rows";

/** What the page of one thing is opened with: what it is, and what was already known of it. */
export interface Opened { provider: string; id: string; name?: string; cover?: string | null; seed?: Playlist }

/** The button that keeps a collection on the phone, which fills as the songs come in. */
export function DownloadButton(props: { provider: string; kind: "Album" | "Playlist"; id: string; name: string; cover: string | null }) {
  const [offers] = createResource(() => core.offersDownloads(props.provider));
  const progress = collectionProgress(props.provider, props.kind, props.id);
  const press = () => {
    // Where songs can be saved as files as well, the button asks which of the two is meant.
    if (savable(props.provider)) return keepMenu({ provider: props.provider, kind: props.kind, id: props.id, name: props.name, cover: props.cover, progress: progress() });
    if (progress()) return void core.removeDownloadedCollection(props.provider, props.kind, props.id);
    void downloadCollection(props.provider, props.kind, props.id, props.name);
  };
  const label = () => {
    const now = progress();
    if (!now) return t("menu-download");
    return now.state === "Done" ? t(savable(props.provider) ? "filter-downloaded" : "menu-remove-download") : progressLine(now);
  };
  return (
    <Show when={offers()}>
      <button class="icon-button press" aria-label={label()} onClick={press}><DownloadMark progress={progress()} size={24} /></button>
    </Show>
  );
}

export function Album(props: Opened) {
  // What was read a moment ago is drawn at once, and the service's word replaces it.
  const [kept] = createResource(() => core.keptAlbum(props.provider, props.id));
  const [read, { refetch }] = createResource(() => core.album(props.provider, props.id));
  const detail = (): AlbumDetail | undefined => (read.error ? undefined : read.latest) ?? kept.latest?.detail;
  // In an object, since an album whose artist has no id is asked about as well.
  const [more] = createResource(() => detail() && !read.loading ? { artist: detail()!.album.artistRefs[0]?.id ?? null } : undefined,
    ({ artist }) => core.albumMore(props.provider, props.id, artist).catch(() => null));
  const album = () => detail()?.album;
  const origin = (): Origin => ({ kind: "Album", id: props.id, name: album()?.name ?? props.name ?? "" });
  const item = (): Item | undefined => album() && { Album: { album: album()! } };
  const [sought, setSought] = createSignal("");
  const shown = createMemo(() => {
    const query = sought().trim().toLocaleLowerCase();
    return (detail()?.tracks ?? []).filter((one) => !query || [one.name, one.artists].some((text) => text.toLocaleLowerCase().includes(query)));
  });
  const discs = createMemo(() => new Set(detail()?.tracks.map((track) => track.discNumber)).size);
  const shelf = (key: string, items: Item[] | undefined, args = {}) => <Shelf title={t(key, args)} items={items ?? []} />;

  return (
    <Page title={album()?.name ?? props.name ?? ""} hero={
      <Hero cover={album()?.cover ?? props.cover} icon="disc-3" title={album()?.name ?? props.name ?? ""} lines={
        <>
          <p class="names">
            <For each={album()?.artistRefs}>
              {(artist, index) => <>{index() > 0 && ", "}<button disabled={!artist.id} onClick={() => open({ at: "artist", provider: props.provider, id: artist.id!, name: artist.name })}>{artist.name}</button></>}
            </For>
          </p>
          <p class="small">{album() ? albumLine(album()!) : "\u00a0"}</p>
        </>
      } actions={
        <PlayActions disabled={!detail()?.tracks.length} onPlay={() => void player.playAll(detail()!.tracks, false, origin())} onShuffle={() => void player.playAll(detail()!.tracks, true, origin())}>
          <IconButton icon={isSaved(props.provider, "Album", props.id) ? "heart-filled" : "heart"} class={isSaved(props.provider, "Album", props.id) ? "liked" : ""}
            label={t(isSaved(props.provider, "Album", props.id) ? "menu-remove-from-library" : "menu-add-to-library")} onClick={() => void save(props.provider, "Album", props.id, album()?.name ?? "")} />
          <DownloadButton provider={props.provider} kind="Album" id={props.id} name={album()?.name ?? ""} cover={album()?.cover ?? null} />
        </PlayActions>
      } />
    } end={<Show when={item()}><IconButton icon="ellipsis" label={t("common-more")} class="disc" onClick={() => itemMenu(item()!)} /></Show>}>
      <Show when={detail()} fallback={<Show when={read.error} fallback={<Loading />}><Trouble error={read.error} retry={() => void refetch()} /></Show>}>
        <Show when={detail()!.tracks.length > 1}><ListTools value={sought()} placeholder={t("common-search")} onInput={setSought} /></Show>
        <div class="arrives"><For each={shown()} fallback={<Empty icon="music" text={t("library-no-matches")} />}>
          {(track, index) => (
            <>
              <Show when={discs() > 1 && track.discNumber !== shown()[index() - 1]?.discNumber}>
                <h2 class="section">{t("album-disc", { number: track.discNumber })}</h2>
              </Show>
              <TrackRow track={track} number={track.trackNumber || detail()!.tracks.indexOf(track) + 1} onPlay={() => void player.play(detail()!.tracks, detail()!.tracks.indexOf(track), origin())} />
            </>
          )}
        </For></div>
        <p class="sum dim">
          {t("count-songs", { count: detail()!.tracks.length })} · {runtime(detail()!.tracks)}
          <Show when={album()!.rights}><br />{album()!.rights}</Show>
        </p>
        {shelf("album-versions", more.latest?.versions.map((album) => ({ Album: { album } })))}
        {shelf("album-also-like", more.latest?.alsoLike.map((album) => ({ Album: { album } })))}
        {shelf("album-similar-artists", more.latest?.similar.map((artist) => ({ Artist: { artist } })))}
      </Show>
    </Page>
  );
}
