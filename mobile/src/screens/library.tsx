import { createEffect, createMemo, createResource, createSignal, For, Match, on, Show, Switch } from "solid-js";
import { core, type Arrangement, type Item, type ListState, type PlaylistRow, type SortField, type Track } from "../core";
import { t } from "../i18n";
import { AccountButton } from "../shell/account";
import { newPlaylist } from "../shell/menus";
import { abilities, account, slug } from "../state/accounts";
import { albumLine, runtime } from "../state/format";
import { changes, WHOLE } from "../state/library";
import { player } from "../state/player";
import { remembered } from "../state/remembered";
import { open, type Place } from "../state/router";
import { PlayActions } from "../ui/actions";
import { Chips, Empty, IconButton, ListTools, Loading, Trouble } from "../ui/controls";
import { Icon } from "../ui/icon";
import { Page } from "../ui/page";
import { Card, ItemRow, Rows, TrackList } from "../ui/rows";
import { raise, SheetRow } from "../ui/sheet";

type Part = "playlists" | "songs" | "albums" | "artists";
const PARTS: Part[] = ["playlists", "songs", "albums", "artists"];
const EMPTY: Record<Part, string> = { playlists: "library-no-playlists", songs: "library-no-songs", albums: "library-no-albums", artists: "library-no-artists" };
const [part, setPart] = remembered<Part>("library", "playlists");
const [grid, setGrid] = remembered("library-grid", true);
const [arranged, setArranged] = remembered<Partial<Record<Part, Arrangement>>>("library-order", {});

const SORTS: Partial<Record<SortField, string>> = { Length: "column-length" };
const sortName = (field: SortField) =>
  t(SORTS[field] ?? `column-${field.replace(/(?!^)([A-Z])/g, "-$1").toLowerCase()}`);

/** The sheet that orders and filters a list, with what fits it. */
export function arrange(state: ListState, now: () => Arrangement, set: (wanted: Arrangement) => void) {
  raise(() => {
    const sieve = (name: "hideExplicit" | "favorites" | "byYou") =>
      set({ ...now(), sieve: { ...now().sieve, [name]: !now().sieve[name] } });
    return (
      <>
        <h2 class="sheet-title">{t("tool-sort")}</h2>
        <For each={state.choices.sorts}>
          {(sort) => {
            const chosen = () => now().sorting?.field === sort.field;
            return (
              <SheetRow label={sortName(sort.field)}
                end={<Show when={chosen()}><Icon name={sort.directed ? (now().sorting!.descending ? "chevron-down" : "chevron-up") : "check"} size={20} /></Show>}
                onClick={() => set({
                  ...now(), seed: Math.floor(Math.random() * 1e9),
                  sorting: { field: sort.field, descending: chosen() ? !now().sorting!.descending : sort.descendsFirst },
                })} />
            );
          }}
        </For>
        <Show when={state.choices.hideExplicit || state.choices.favorites || state.choices.byYou}>
          <h2 class="sheet-title">{t("tool-filters")}</h2>
          <For each={([["hideExplicit", "filter-hide-explicit"], ["favorites", "filter-favorites"], ["byYou", "filter-owned"]] as const).filter(([name]) => state.choices[name])}>
            {([name, label]) => <SheetRow label={t(label)} end={<Show when={now().sieve[name]}><Icon name="check" size={20} /></Show>} onClick={() => sieve(name)} />}
          </For>
        </Show>
      </>
    );
  });
}

interface List { state: ListState; tracks?: Track[]; items?: Item[]; rows?: PlaylistRow[] }

async function read(provider: string, part: Part, wanted: Arrangement): Promise<List> {
  switch (part) {
    case "songs": { const { rows, state } = await core.librarySongs(provider, wanted); return { state, tracks: rows }; }
    case "albums": { const { rows, state } = await core.libraryAlbums(provider, wanted); return { state, items: rows.map((album) => ({ Album: { album } })) }; }
    case "artists": { const { rows, state } = await core.libraryArtists(provider, wanted); return { state, items: rows.map((artist) => ({ Artist: { artist } })) }; }
    case "playlists": { const { rows, state } = await core.libraryPlaylists(provider, wanted); return { state, rows }; }
  }
}

const FolderRow = (props: { row: PlaylistRow }) => {
  const row = props.row;
  if ("Playlist" in row) return <ItemRow item={{ Playlist: row.Playlist }} detail={t("count-tracks", { count: row.Playlist.playlist.trackCount })} />;
  const { provider, id, name, playlists } = row.Folder.folder;
  return (
    <button class="row" onClick={() => open({ at: "folder", provider, id, name })}>
      <div class="thumb"><div class="cover"><Icon name="folder" class="stand-in" /></div></div>
      <div class="grow"><div class="name clip">{name}</div><div class="line dim">{t("count-playlists", { count: playlists })}</div></div>
      <Icon name="chevron-right" size={18} class="dim" />
    </button>
  );
};

export function Library() {
  const wanted = () => arranged()[part()] ?? WHOLE;
  const [sought, setSought] = createSignal("");
  const [list, { refetch }] = createResource(
    () => slug() ? [slug(), part(), wanted(), changes(), account()?.away] as const : undefined,
    ([slug, part, wanted]) => read(slug, part, wanted).then((list) => ({ ...list, part, of: slug })),
  );
  // Another part or account never shows the rows of the last one while its own are read.
  const shown = () => list.error ? undefined : list.latest?.part === part() && list.latest.of === slug() ? list.latest : undefined;
  createEffect(on(part, () => setSought(""), { defer: true }));

  const match = (...texts: string[]) => {
    const query = sought().trim().toLocaleLowerCase();
    return !query || texts.some((text) => text.toLocaleLowerCase().includes(query));
  };
  const tracks = createMemo(() => shown()?.tracks?.filter((one) => match(one.name, one.artists, one.album)) ?? []);
  const items = createMemo(() => shown()?.items?.filter((item) =>
    "Album" in item ? match(item.Album.album.name, item.Album.album.artists) : "Artist" in item && match(item.Artist.artist.name)) ?? []);
  const rows = createMemo(() => shown()?.rows?.filter((row) => match("Folder" in row ? row.Folder.folder.name : row.Playlist.playlist.name)) ?? []);
  const empty = () => !tracks().length && !items().length && !rows().length;

  return (
    <Page root title={t("nav-library")} refresh={() => core.openLibrary(slug(), true)} end={<AccountButton />}
      pinned={<Chips chosen={part()} onChoose={setPart} options={PARTS.map((id) => ({ id, label: t(`nav-${id}`) }))} />}>
      <Show when={shown()} fallback={<Show when={list.error} fallback={<Loading />}><Trouble error={list.error} retry={() => void refetch()} /></Show>}>
        <ListTools value={sought()} placeholder={t("filter-library")} onInput={setSought}>
          <IconButton icon="arrow-up-down" size={20} on={wanted().sorting !== null} label={wanted().sorting ? `${t("tool-sort")}: ${sortName(wanted().sorting!.field)}` : t("tool-sort")}
            onClick={() => arrange(shown()!.state, wanted, (next) => setArranged({ ...arranged(), [part()]: next }))} />
          <Show when={part() === "playlists" && abilities()?.playlists}>
            <IconButton icon="plus" size={22} label={t("menu-new-playlist")} onClick={() => newPlaylist(slug())} />
          </Show>
          <Show when={part() === "albums" || part() === "artists"}>
            <IconButton icon={grid() ? "list" : "layout-grid"} size={20} label={t(grid() ? "view-list" : "view-cards")} onClick={() => setGrid(!grid())} />
          </Show>
        </ListTools>
        <Show when={!empty()} fallback={
          <Show when={!shown()!.state.loading} fallback={<Loading />}>
            <Empty icon="library-big" text={t(sought() || shown()!.state.total ? "library-no-matches" : EMPTY[part()])} />
          </Show>
        }>
          <Switch>
            <Match when={part() === "songs"}>
              <PlayActions onPlay={() => void player.playAll(tracks(), false, { kind: "Library", id: "", name: t("library-liked-songs") })}
                onShuffle={() => void player.playAll(tracks(), true, { kind: "Library", id: "", name: t("library-liked-songs") })} />
              <TrackList tracks={tracks()} origin={{ kind: "Library", id: "", name: t("library-liked-songs") }} />
              <p class="sum dim">{t("count-songs", { count: tracks().length })} · {runtime(tracks())}</p>
            </Match>
            <Match when={part() === "playlists"}><Rows each={rows()} height={60}>{(row) => <FolderRow row={row} />}</Rows></Match>
            <Match when={grid()}>
              <div class="grid" classList={{ faces: part() === "artists" }}>
                <For each={items()}>{(item) => <Card item={item} />}</For>
              </div>
            </Match>
            <Match when={true}><Rows each={items()} height={60}>{(item) => <ItemRow item={item} detail={"Album" in item ? `${item.Album.album.artists} · ${albumLine(item.Album.album)}` : undefined} />}</Rows></Match>
          </Switch>
        </Show>
      </Show>
    </Page>
  );
}

export function Folder(props: Extract<Place, { at: "folder" }>) {
  const [rows, { refetch }] = createResource(changes, () => core.folderPlaylists(props.provider, props.id));
  return (
    <Page title={props.name}>
      <Show when={!rows.error} fallback={<Trouble error={rows.error} retry={() => void refetch()} />}>
        <Show when={rows.state !== "pending"} fallback={<Loading />}>
          <For each={rows.latest ?? []} fallback={<Empty icon="folder" text={t(rows.latest ? "folder-empty" : "folder-missing")} />}>{(row) => <FolderRow row={row} />}</For>
        </Show>
      </Show>
    </Page>
  );
}
