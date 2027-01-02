import { createEffect, createMemo, createResource, createSignal, For, Show } from "solid-js";
import { core, type Album, type ArtistDetail, type ArtistMore, type DiscographyKind, type Item, type Origin, type ReleasePage } from "../core";
import { t } from "../i18n";
import { itemMenu } from "../shell/menus";
import { albumLine, counted } from "../state/format";
import { isSaved, save, WHOLE } from "../state/library";
import { player } from "../state/player";
import { open } from "../state/router";
import { toast } from "../state/toasts";
import { PlayActions } from "../ui/actions";
import { blended, toned } from "../ui/color";
import { Button, Chips, Empty, IconButton, Loading, Trouble } from "../ui/controls";
import { Glow, Portrait } from "../ui/melt";
import { Page } from "../ui/page";
import { Card, Shelf, ShelfTitle, TrackList, TrackRow } from "../ui/rows";
import { isDark, wearPictures } from "../theme";
import { raise } from "../ui/sheet";
import type { Opened } from "./album";

const KINDS: Record<DiscographyKind, string> = { All: "artist-filter-all", Albums: "nav-albums", Singles: "artist-filter-singles", Eps: "artist-filter-eps" };
/** How many covers stand in for an artist without a picture. */
const LATEST = 6;

export function Artist(props: Opened) {
  const [kept] = createResource(() => core.keptArtist(props.provider, props.id));
  const [read, { refetch }] = createResource(() => core.artist(props.provider, props.id));
  const [more, setMore] = createSignal<ArtistMore | null>(null);
  const [kind, setKind] = createSignal<DiscographyKind>("All");
  const detail = (): ArtistDetail | undefined => (read.error ? undefined : read.latest) ?? kept.latest?.detail;
  const rest = () => more() ?? kept.latest?.more ?? null;

  // What takes longer comes after the page is there, and the releases come through the sink.
  const [releases, setReleases] = createSignal<ReleasePage | null>(null);
  createEffect(() => {
    if (read.state !== "ready") return;
    const found = read();
    void core.artistMore(props.provider, props.id, found.topTracks.map((track) => track.id), found.albums[0]?.id ?? null,
      ({ value }) => { setMore(value); if (value.releases) setReleases(value.releases); })
      .then((value) => setMore((before) => ({ ...value, releases: value.releases ?? before?.releases ?? null })))
      .catch(() => {});
  });
  const [growing, setGrowing] = createSignal(false);
  /** Some services hand singles out a page at a time. */
  const grow = async () => {
    setGrowing(true);
    await core.growReleases(props.provider, props.id, kind()).then(setReleases).catch(() => toast(t("trouble-not-loaded"), { failed: true }));
    setGrowing(false);
  };
  const page = () => releases() ?? kept.latest?.releases ?? null;

  const origin = (): Origin => ({ kind: "Artist", id: props.id, name: detail()?.name ?? props.name ?? "" });
  const top = createMemo(() => [...(detail()?.topTracks ?? []), ...(rest()?.topTracks ?? [])]);
  const chosen = () => page()?.lists.find((list) => list.kind === kind());
  const albums = createMemo<Album[]>(() => {
    const list = chosen();
    if (page() && list) return list.seats.map((seat) => page()!.albums[seat]).filter(Boolean);
    return [...(detail()?.albums ?? []), ...(rest()?.albums ?? [])];
  });
  const item = (): Item | undefined => detail() && {
    Artist: { artist: { provider: props.provider, id: props.id, name: detail()!.name, cover: detail()!.cover } },
  };
  // Some services name a picture for every artist, whether there is one or not.
  const [missing, setMissing] = createSignal<string[]>([]);
  const photo = () => [detail()?.cover, props.cover].find((cover) => cover && !missing().includes(cover));

  // Without a picture the newest covers give the page its colour.
  const covers = createMemo(() => {
    if (!detail() || photo()) return undefined;
    const newest = [...albums()].sort((a, b) => b.year - a.year).map((album) => album.cover);
    const found = [...new Set([...newest, ...top().map((track) => track.cover)].filter((cover) => cover !== null))].slice(0, LATEST);
    return found.length ? found : undefined;
  }, undefined, { equals: (a, b) => a?.join() === b?.join() });
  const [blend] = createResource(covers, blended);
  // The whole app takes the colours of the artist while the page is open: of the picture, or else of
  // the latest covers.
  wearPictures(createMemo(() => { const own = photo(); return own ? [own] : covers(); }, undefined, { equals: (a, b) => a?.join() === b?.join() }));
  const glow = () => blend.latest && (isDark() ? toned(blend.latest, 0.26, 0.44) : toned(blend.latest, 0.62, 0.8));

  const play = (shuffled: boolean) => core.playCollection(props.provider, origin(), shuffled)
    .catch(() => top().length ? player.playAll(top(), shuffled, origin()) : toast(t("toast-nothing-available"), { failed: true }));
  const Words = () => (
    <>
      <h1>{detail()?.name ?? props.name}</h1>
      <p class="dim">{detail()?.monthlyListeners ? counted("artist-monthly-listeners", detail()!.monthlyListeners!) : t("artist-eyebrow")}</p>
    </>
  );

  return (
    <Page title={detail()?.name ?? props.name ?? ""} hero={
      <Show when={photo()} fallback={<Glow color={glow()}><Words /></Glow>}>
        <Portrait address={photo()!} onMissing={() => setMissing((before) => [...before, photo()!])}><Words /></Portrait>
      </Show>
    } end={<Show when={item()}><IconButton icon="ellipsis" label={t("common-more")} class="disc" onClick={() => itemMenu(item()!)} /></Show>}>
      <Show when={detail()} fallback={<Show when={read.error} fallback={<Loading />}><Trouble error={read.error} retry={() => void refetch()} /></Show>}>
        <PlayActions onPlay={() => void play(false)} onShuffle={() => void play(true)}>
          <IconButton icon={isSaved(props.provider, "Artist", props.id) ? "heart-filled" : "heart"} class={isSaved(props.provider, "Artist", props.id) ? "liked" : ""}
            label={t(isSaved(props.provider, "Artist", props.id) ? "menu-remove-from-library" : "menu-add-to-library")} onClick={() => void save(props.provider, "Artist", props.id, detail()!.name)} />
        </PlayActions>

        <ShelfTitle title={t("artist-popular")} onMore={() => open({ at: "artist-songs", provider: props.provider, id: props.id, name: detail()!.name })} />
        <For each={top().slice(0, 5)} fallback={<p class="inset dim">{t("artist-popular-empty")}</p>}>
          {(track, index) => <TrackRow track={track} detail={track.album} onPlay={() => void player.play(top(), index(), origin())} />}
        </For>

        <Show when={albums().length || page()}>
          <ShelfTitle title={t("artist-releases")} />
          <Show when={(page()?.lists.length ?? 0) > 1}>
            <Chips chosen={kind()} onChoose={setKind} options={page()!.lists.map((list) => ({ id: list.kind, label: t(KINDS[list.kind]) }))} />
          </Show>
          <div class="shelf-cards"><For each={albums()}>{(album) => <Card item={{ Album: { album } }} detail={albumLine(album)} />}</For></div>
          <Show when={releases() && chosen() && !chosen()!.whole}>
            <div class="middle"><Button label={t("releases-load-more")} busy={growing()} onClick={() => void grow()} /></div>
          </Show>
        </Show>
        <Shelf title={t("artist-playlists")} items={rest()?.playlists.map((playlist) => ({ Playlist: { playlist } })) ?? []} />
        <Shelf title={t("artist-appears-on")} items={rest()?.appearsOn.map((album) => ({ Album: { album } })) ?? []} />

        <Show when={detail()!.biography}>
          <ShelfTitle title={t("artist-about")} />
          <button class="about press" onClick={() => raise(() => <div class="sheet-form"><h2>{detail()!.name}</h2><p class="reading">{detail()!.biography}</p></div>)}>
            <p>{detail()!.biography}</p>
            <span class="dim">{t("mobile-show-more")}</span>
          </button>
        </Show>
        <Shelf title={t("album-similar-artists")} items={rest()?.similar.map((artist) => ({ Artist: { artist } })) ?? []} />
      </Show>
    </Page>
  );
}

/** Every song of an artist. */
export function ArtistSongs(props: Opened) {
  const [list, { refetch }] = createResource(async () => {
    const there = await core.artistSongs(props.provider, props.id, WHOLE);
    if (!there.state.loading) return there;
    await core.finishArtistSongs(props.provider, props.id);
    return core.artistSongs(props.provider, props.id, WHOLE);
  });
  const origin = (): Origin => ({ kind: "Artist", id: props.id, name: props.name ?? "" });
  return (
    <Page title={props.name ?? t("nav-songs")}>
      <Show when={!list.error} fallback={<Trouble error={list.error} retry={() => void refetch()} />}>
        <Show when={list.latest} fallback={<Loading />}>
          <Show when={list.latest!.rows.length} fallback={<Empty icon="music" text={t("artist-popular-empty")} />}>
            <TrackList tracks={list.latest!.rows} origin={origin()} detail={(track) => track.album} />
          </Show>
        </Show>
      </Show>
    </Page>
  );
}
