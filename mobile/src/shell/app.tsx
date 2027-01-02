import { onBackButtonPress } from "@tauri-apps/api/app";
import { createEffect, For, lazy, Match, onMount, Show, Suspense, Switch } from "solid-js";
import { phone } from "../bridge";
import { t } from "../i18n";
import { accounts, known } from "../state/accounts";
import { track } from "../state/player";
import { back, opened, playerOpen, setPlayerOpen, show, type Tab, tab, TABS, type Entry, way } from "../state/router";
import { dismiss, leaving, toasts } from "../state/toasts";
import { Loading } from "../ui/controls";
import { Icon } from "../ui/icon";
import { lowerTop, raised, Sheets } from "../ui/sheet";
import { Stack } from "../ui/stack";
import { Album } from "../screens/album";
import { Artist, ArtistSongs } from "../screens/artist";
import { Browse } from "../screens/browse";
import { Downloads } from "../screens/downloads";
import { EditPlaylist } from "../screens/edit-playlist";
import { Home } from "../screens/home";
import { Folder, Library } from "../screens/library";
import { Playlist } from "../screens/playlist";
import { Recents } from "../screens/recents";
import { Releases } from "../screens/releases";
import { Search } from "../screens/search";
import { Song } from "../screens/song";
import { User } from "../screens/user";
import { Welcome } from "../screens/welcome";
import { covering, FullPlayer, MiniPlayer } from "./player";

// The settings are seldom opened, so a launch does not read them.
const Settings = lazy(() => import("../screens/settings"));

const TAB: Record<Tab, { icon: string; label: string }> = {
  home: { icon: "house", label: "nav-home" },
  search: { icon: "search", label: "nav-search" },
  library: { icon: "library-big", label: "sidebar-library" },
  releases: { icon: "sparkles", label: "nav-releases" },
  recents: { icon: "rotate-ccw-clock", label: "nav-history" },
};
const FIRST: Record<Tab, () => any> = { home: Home, search: Search, library: Library, releases: Releases, recents: Recents };

function page({ place }: Entry, of: Tab) {
  switch (place.at) {
    case "tab": { const First = FIRST[of]; return <First />; }
    case "album": return <Album {...place} />;
    case "artist": return <Artist {...place} />;
    case "artist-songs": return <ArtistSongs {...place} />;
    case "playlist": return <Playlist {...place} />;
    case "edit-playlist": return <EditPlaylist {...place} />;
    case "song": return <Song {...place} />;
    case "user": return <User {...place} />;
    case "folder": return <Folder {...place} />;
    case "browse": return <Browse {...place} />;
    case "downloads": return <Downloads />;
    case "settings": return <Suspense fallback={<Loading />}><Settings /></Suspense>;
    case "setting": return <Suspense fallback={<Loading />}><Settings page={place.page} /></Suspense>;
  }
}

/** Takes back whatever is on top: a sheet, the player, a page, and last the app itself. */
function goBack() {
  if (lowerTop()) return;
  if (playerOpen()) return void setPlayerOpen(false);
  if (back()) return;
  if (tab() !== "home") return show("home");
  void phone.leave();
}

export function App() {
  onMount(() => {
    onBackButtonPress(goBack).catch(() => {});
    addEventListener("keydown", (event) => event.key === "Escape" && goBack());
  });
  createEffect(() => document.documentElement.style.setProperty("--mini-shown", track() ? "var(--mini)" : "0px"));
  return (
    <>
      <div class="under" inert={raised()}><Show when={known()} fallback={<Loading />}>
        <Switch>
          <Match when={accounts().length === 0}><Welcome /></Match>
          <Match when={true}>
            <main classList={{ covered: covering() }} style={{ "--way": way() }}>
              <For each={TABS}>{(of) => <Show when={opened().has(of)}><Stack tab={of} page={(entry) => page(entry, of)} /></Show>}</For>
            </main>
            <div class="dock" classList={{ covered: covering() }}>
              <Show when={track()}><MiniPlayer /></Show>
              <nav aria-label={t("mobile-nav-label")}>
                <For each={TABS}>
                  {(of) => (
                    <button aria-current={tab() === of ? "page" : undefined} onClick={() => show(of)}>
                      <Icon name={tab() === of ? `${TAB[of].icon}-filled` : TAB[of].icon} size={25} /><span class="clip">{t(TAB[of].label)}</span>
                    </button>
                  )}
                </For>
              </nav>
            </div>
            <FullPlayer />
          </Match>
        </Switch>
      </Show></div>
      <Sheets />
      <div class="toasts" role="status" aria-live="polite">
        <For each={toasts()}>
          {(one) => (
            <div class="toast" classList={{ failed: one.failed, leaving: leaving() === one.id }} onClick={() => dismiss(one.id)}>
              <span class="grow">{one.text}</span>
              <Show when={one.action}>
                <button onClick={() => { one.action!.run(); dismiss(one.id); }}>{one.action!.label}</button>
              </Show>
            </div>
          )}
        </For>
      </div>
    </>
  );
}
