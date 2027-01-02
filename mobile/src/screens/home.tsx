import { createEffect, createMemo, createSignal, For, on, Show } from "solid-js";
import { core, type HomeFeed, type ShelfLink } from "../core";
import { t, titled } from "../i18n";
import { account, slug } from "../state/accounts";
import { open, show, tab } from "../state/router";
import { AccountButton } from "../shell/account";
import { Loading, Trouble } from "../ui/controls";
import { Cover } from "../ui/cover";
import { hold } from "../ui/gesture";
import { Page } from "../ui/page";
import { about, openItem, Shelf, SongShelf } from "../ui/rows";
import { itemMenu } from "../shell/menus";

/** Follows the link of a shelf to the page that shows all of it. */
export function follow(provider: string, link: ShelfLink, name: string) {
  if (link === "Releases") return show("releases");
  if (link === "Recents") return show("recents");
  open({ at: "browse", provider, name, page: link === "Picks" ? "Picks" : link });
}

/** How many songs stand over each other in the shelf of quick picks. */
const COLUMN = 4;

export function Home() {
  const [feed, setFeed] = createSignal<HomeFeed | null>(null);
  const [error, setError] = createSignal<unknown>(null);
  /** What moves the page about waits until nobody looks at it. */
  let settled: HomeFeed | null = null;
  let asked = "";

  const read = async () => {
    const provider = slug();
    if (!provider) return;
    asked = provider;
    setError(null);
    try {
      await core.home(provider, ({ kind, value }) => {
        if (provider !== slug()) return;
        if (kind === "feed" || tab() !== "home" || !feed()) { settled = null; setFeed(value); }
        else settled = value;
      });
    } catch (failed) {
      if (provider === slug()) setError(failed);
    }
  };
  createEffect(on(() => [slug(), account()?.away] as const, ([provider]) => {
    if (provider !== asked) { settled = null; setFeed(null); }
    void read();
  }));
  createEffect(on(tab, (tab) => {
    if (tab === "home" || !settled) return;
    setFeed(settled);
    settled = null;
  }));

  /** The songs among the quick picks, which get a shelf of their own once there are a few. */
  const songs = createMemo(() => {
    const songs = feed()?.quickPicks.flatMap((item) => ("Track" in item ? [item.Track.track] : [])) ?? [];
    return songs.length < COLUMN ? [] : songs;
  });
  const tiles = () => feed()!.quickPicks.filter((item) => !songs().length || !("Track" in item)).slice(0, 8);

  return (
    <Page root title={t("nav-home")} end={<AccountButton />} refresh={read}>
      <Show when={feed()} fallback={<Show when={error()} fallback={<Loading />}><Trouble error={error()} retry={() => void read()} /></Show>}>
        <div class="picks">
          <For each={tiles()}>
            {(item) => (
              <button class="pick press" ref={(element) => hold(element, () => itemMenu(item))} onClick={() => openItem(item)}>
                <Cover address={about(item).cover} icon={about(item).icon} eager />
                <span class="name two-lines">{about(item).name}</span>
              </button>
            )}
          </For>
        </div>
        <Show when={songs().length}><SongShelf title={t("home-quick-picks")} tracks={songs()} /></Show>
        <For each={feed()!.shelves}>
          {(shelf) => <Shelf title={titled(shelf.title)} items={shelf.items} onMore={shelf.more ? () => follow(slug(), shelf.more!, titled(shelf.title)) : undefined} />}
        </For>
      </Show>
    </Page>
  );
}
