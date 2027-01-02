import { createEffect, createMemo, createResource, createSignal, For, on, Show } from "solid-js";
import { core, type Item, type SearchResults } from "../core";
import { t } from "../i18n";
import { AccountButton } from "../shell/account";
import { account, slug } from "../state/accounts";
import { player } from "../state/player";
import { remembered } from "../state/remembered";
import { open } from "../state/router";
import { Chips, Empty, IconButton, Loading, SearchField, Trouble } from "../ui/controls";
import { Cover } from "../ui/cover";
import { Icon } from "../ui/icon";
import { Page } from "../ui/page";
import { ItemRow, openItem, TrackRow } from "../ui/rows";

/** How long the typing rests before it is searched for, in milliseconds. */
const PAUSE = 120;
type Kind = "all" | "songs" | "albums" | "artists" | "playlists";
const [recent, setRecent] = remembered<string[]>("searches", []);
const remember = (query: string) => setRecent([query, ...recent().filter((one) => one !== query)].slice(0, 12));

export function Search() {
  const [query, setQuery] = createSignal("");
  const [kind, setKind] = createSignal<Kind>("all");
  const [results, setResults] = createSignal<SearchResults | null>(null);
  const [error, setError] = createSignal<unknown>(null);
  const [busy, setBusy] = createSignal(false);
  /** Why a link leads nowhere. */
  const [dead, setDead] = createSignal<string | null>(null);
  const [genres] = createResource(() => account()?.away ? undefined : slug() || undefined, (slug) => core.genres(slug).catch(() => []));
  let asks = 0;
  let pause = 0;

  const ask = async (again = false) => {
    const [wanted, provider, number] = [query().trim(), slug(), ++asks];
    setError(null);
    setDead(null);
    if (!wanted) { setResults(null); setBusy(false); return; }
    if (/^(https?:\/\/|spotify:)\S+$/.test(wanted)) {
      setResults(null);
      return openLink(wanted, () => number === asks && query().trim() === wanted && slug() === provider);
    }
    setBusy(true);
    try {
      await core.search(provider, wanted, ({ value }) => number === asks && setResults(value));
    } catch (failed) {
      if (number !== asks) return;
      // Two letters typed at once may reach the core the wrong way round, and then the older search
      // stops this one. Asked once more, it is the last.
      if (!again) return void ask(true);
      setError(failed);
    }
    if (number === asks) setBusy(false);
  };
  createEffect(on([query, slug], () => {
    clearTimeout(pause);
    pause = window.setTimeout(() => void ask(), query().trim() ? PAUSE : 0);
  }, { defer: true }));

  /** Opens what a link leads to, if the listener is still `waiting` for it. */
  const openLink = async (link: string, waiting: () => boolean) => {
    const answer = await core.openLink(link).catch(() => "Nowhere" as const);
    if (!waiting()) return;
    if (typeof answer === "string") return setDead(t("toast-link-unreadable"));
    if ("SignIn" in answer) return setDead(t("toast-link-sign-in", { name: answer.SignIn.service }));
    setQuery("");
    openItem(answer.Item.item);
  };

  const wrap = (found: SearchResults): Record<Exclude<Kind, "all" | "songs">, Item[]> => ({
    albums: found.albums.map((album) => ({ Album: { album } })),
    artists: found.artists.map((artist) => ({ Artist: { artist } })),
    playlists: found.playlists.map((playlist) => ({ Playlist: { playlist } })),
  });
  const items = createMemo(() => results() && wrap(results()!));
  const nothing = () => results() && !results()!.tracks.length && Object.values(items()!).every((list) => !list.length);
  const labels: Record<Kind, string> = { all: "artist-filter-all", songs: "nav-songs", albums: "nav-albums", artists: "nav-artists", playlists: "nav-playlists" };
  const songs = (count?: number) => (
    <For each={results()!.tracks.slice(0, count)}>
      {(track, index) => <TrackRow track={track} onPlay={() => {
        remember(query().trim());
        void player.play(results()!.tracks, index(), { kind: "Search", id: "", name: query().trim() });
      }} />}
    </For>
  );
  const rows = (list: Item[], count?: number) => (
    <For each={list.slice(0, count)}>{(item) => <ItemRow item={item} onOpen={() => { remember(query().trim()); openItem(item); }} />}</For>
  );

  return (
    <Page root title={t("nav-search")} end={<AccountButton />} pinned={
      <>
        <SearchField value={query()} placeholder={t("search-placeholder")} onInput={setQuery} onSubmit={() => remember(query().trim())} />
        <Show when={results() && !nothing()}>
          <Chips chosen={kind()} onChoose={setKind} options={(Object.keys(labels) as Kind[]).map((id) => ({ id, label: t(labels[id]) }))} />
        </Show>
      </>
    }>
      <Show when={query().trim()} fallback={
        <>
          <Show when={recent().length}>
            <h2 class="section">{t("search-recent")}</h2>
            <For each={recent().slice(0, 6)}>
              {(one) => (
                <div class="row slim" role="button" tabindex="0" onClick={() => setQuery(one)}>
                  <Icon name="rotate-ccw-clock" size={18} class="dim" /><span class="grow clip">{one}</span>
                  <IconButton icon="x" size={18} class="dim" label={t("search-forget")} onClick={() => setRecent(recent().filter((other) => other !== one))} />
                </div>
              )}
            </For>
          </Show>
          <Show when={genres()?.length} fallback={<Show when={!recent().length && !genres.loading}>
            <div class="middle"><Icon name="search" size={30} class="dim" /><h2>{t("mobile-search-empty-title")}</h2>
              <p class="dim">{t("mobile-search-empty-detail", { service: account()?.service ?? "" })}</p></div>
          </Show>}>
            <h2 class="section">{t("search-browse")}</h2>
            <div class="genres">
              <For each={genres()}>
                {(genre, index) => (
                  <button class="genre press" style={{ "--hue": (index() * 47) % 360 }}
                    onClick={() => open({ at: "browse", provider: genre.provider, page: { Genre: { id: genre.id, title: genre.name } }, name: genre.name })}>
                    <span class="name">{genre.name}</span><Show when={genre.cover}><Cover address={genre.cover} /></Show>
                  </button>
                )}
              </For>
            </div>
          </Show>
        </>
      }>
        <Show when={results()} fallback={<Show when={error()} fallback={<Show when={dead()} fallback={<Loading />}><Empty icon="link" text={dead()!} /></Show>}><Trouble error={error()} retry={() => void ask()} /></Show>}>
          {/* What was found before it failed stays, with the word about it on top. */}
          <Show when={error()}><Trouble error={error()} retry={() => void ask()} /></Show>
          <Show when={!nothing()} fallback={<Show when={!error()}><Show when={!busy()} fallback={<Loading />}><Empty icon="search" text={t("mobile-search-nothing", { query: query().trim() })} /></Show></Show>}>
            <Show when={kind() === "all"}>
              <Show when={results()!.best}>
                {(best) => <><h2 class="section">{t("search-best-match")}</h2>
                  {"Track" in best() ? songs(1) : rows([best()])}</>}
              </Show>
              <Show when={results()!.tracks.length}><h2 class="section">{t("nav-songs")}</h2>{songs(5)}</Show>
              <For each={["artists", "albums", "playlists"] as const}>
                {(list) => <Show when={items()![list].length}><h2 class="section">{t(labels[list])}</h2>{rows(items()![list], 4)}</Show>}
              </For>
            </Show>
            <Show when={kind() === "songs"}>{songs()}</Show>
            <Show when={kind() !== "all" && kind() !== "songs"}>{rows(items()![kind() as "albums"])}</Show>
          </Show>
        </Show>
      </Show>
    </Page>
  );
}
