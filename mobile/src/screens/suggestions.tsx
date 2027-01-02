import { createSignal, For, onCleanup, onMount, Show } from "solid-js";
import { phone } from "../bridge";
import type { Track } from "../core";
import { t } from "../i18n";
import { player } from "../state/player";
import { addSongs } from "../state/playlists";
import { toast } from "../state/toasts";
import { playlistTrouble } from "../state/trouble";
import { IconButton } from "../ui/controls";
import { Icon } from "../ui/icon";
import { TrackRow } from "../ui/rows";

/** How many songs are suggested at a time. */
const DEALT = 6;
/** How long a song that was added stays to show it, in milliseconds. */
const SHOWN = 700;

/** Songs that go with a playlist, under its own. Each can be heard and added, and the button brings
 *  others. Where the service recommends nothing, nothing is drawn. */
export function Suggestions(props: { provider: string; id: string; name: string; held: () => string[] }) {
  let root!: HTMLElement;
  const [songs, setSongs] = createSignal<Track[] | null>(null);
  const [busy, setBusy] = createSignal(false);
  /** The songs that were added and are about to leave the list. */
  const [taken, setTaken] = createSignal<Record<string, "adding" | "added">>({});

  /** Brings `count` songs in place of those there, or after them. */
  const deal = async (count = DEALT, keep = false) => {
    if (busy()) return;
    setBusy(true);
    try {
      // Once everything was shown the songs start over, and those still on screen must not come twice.
      const held = [...props.held(), ...Object.keys(taken()), ...(keep ? songs() ?? [] : []).map((song) => song.id)];
      const found = await phone.suggestSongs(props.provider, props.id, held, count);
      setSongs((now) => [...(keep ? now ?? [] : []), ...found]);
    } catch (error) {
      // The first time nobody asked for them, so a service that has none is not worth a word.
      if (songs()) toast(t("trouble-not-loaded"), { failed: true });
      else console.warn("suggestions:", error);
    }
    setBusy(false);
  };
  // The service is only asked once somebody scrolls down to the end of the playlist.
  onMount(() => {
    const near = new IntersectionObserver(([seen]) => {
      if (!seen.isIntersecting) return;
      near.disconnect();
      void deal();
    }, { root: root.closest("[data-scroller]"), rootMargin: "500px" });
    near.observe(root);
    onCleanup(() => near.disconnect());
  });

  const add = async (song: Track) => {
    if (taken()[song.id]) return;
    setTaken((now) => ({ ...now, [song.id]: "adding" }));
    try {
      await addSongs(props.provider, props.id, [song.id]);
      setTaken((now) => ({ ...now, [song.id]: "added" }));
      setTimeout(() => {
        const rest = songs()!.filter((one) => one.id !== song.id);
        setSongs(rest);
        if (rest.length < DEALT / 2) void deal(DEALT - rest.length, true);
      }, SHOWN);
    } catch (error) {
      setTaken(({ [song.id]: _, ...now }) => now);
      toast(playlistTrouble(error), { failed: true });
    }
  };

  return (
    <section class="suggested" ref={root} aria-busy={busy()}>
      <Show when={songs()?.length || (songs() && busy())}>
        <div class="suggested-head">
          <div class="grow"><h2>{t("mobile-suggested")}</h2><p class="dim small">{t("mobile-suggested-detail")}</p></div>
          <button class="chip press" disabled={busy()} onClick={() => void deal()}>
            <span class="turning" classList={{ busy: busy() }}><Icon name="refresh-cw" size={15} /></span>{t("app-refresh")}
          </button>
        </div>
        <div class="suggested-songs" classList={{ stale: busy() }}>
          <For each={songs()!}>
            {(song, index) => (
              <div class="suggestion" classList={{ leaving: taken()[song.id] === "added" }} style={{ "--nth": index() }}>
                <TrackRow track={song} onPlay={() => void player.play(songs()!, index(), null)} end={
                  <IconButton icon={taken()[song.id] === "added" ? "check" : "plus"} disabled={taken()[song.id] === "adding"} class="add"
                    label={t(taken()[song.id] === "added" ? "toast-track-added" : "mobile-suggested-add", { name: taken()[song.id] === "added" ? props.name : song.name })} onClick={() => void add(song)} />
                } />
              </div>
            )}
          </For>
        </div>
      </Show>
    </section>
  );
}
