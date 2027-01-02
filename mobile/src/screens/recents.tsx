import { createEffect, createMemo, createSignal, For, on, onCleanup, onMount, Show } from "solid-js";
import { hear } from "../bridge";
import { core, type Played, type PlayLog } from "../core";
import { t } from "../i18n";
import { AccountButton } from "../shell/account";
import { slug } from "../state/accounts";
import { when } from "../state/format";
import { player } from "../state/player";
import { toast } from "../state/toasts";
import { IconButton, Loading, Spinner, Trouble } from "../ui/controls";
import { Icon } from "../ui/icon";
import { Page } from "../ui/page";
import { TrackRow } from "../ui/rows";
import { confirm } from "../ui/sheet";

const dayOf = (played: Played) => (played.at ? new Date(played.at * 1000).toDateString() : "");
function dayName(at: number): string {
  const date = new Date(at * 1000);
  const days = Math.round((new Date().setHours(0, 0, 0, 0) - new Date(date).setHours(0, 0, 0, 0)) / 86400000);
  const words = new Intl.RelativeTimeFormat(document.documentElement.lang, { numeric: "auto" });
  const text = days < 2 ? words.format(-days, "day")
    : date.toLocaleDateString(document.documentElement.lang, { weekday: "long", month: "long", day: "numeric" });
  return text.charAt(0).toLocaleUpperCase() + text.slice(1);
}

export function Recents() {
  const [log, setLog] = createSignal<PlayLog | null>(null);
  const [error, setError] = createSignal<unknown>(null);
  const [older, setOlder] = createSignal(false);
  let foot!: HTMLDivElement;
  const read = async () => {
    const provider = slug();
    if (!provider) return;
    setError(null);
    await core.keptRecents(provider).then((kept) => provider === slug() && !log() && kept?.plays.length && setLog(kept)).catch(() => {});
    await core.recents(provider).then((found) => provider === slug() && setLog(found), (failed) => provider === slug() && setError(failed));
  };
  createEffect(on(slug, () => { setLog(null); void read(); }));
  onCleanup(hear((event) => event.kind === "history" && void read()));

  const more = async () => {
    if (older() || !log()?.more) return;
    const provider = slug();
    setOlder(true);
    await core.olderPlays(provider).then((found) => provider === slug() && setLog(found)).catch(() => {});
    setOlder(false);
  };
  onMount(() => {
    const watch = new IntersectionObserver(([seen]) => seen.isIntersecting && void more(), { rootMargin: "600px" });
    watch.observe(foot);
    onCleanup(() => watch.disconnect());
  });
  const tracks = createMemo(() => log()?.plays.map((played) => played.track) ?? []);
  const clear = () => confirm(t("history-clear-title"), t(log()?.everywhere ? "history-clear-confirm-account" : "history-clear-confirm"), t("history-clear"), () => {
    const provider = slug();
    void core.clearHistory(provider).then(() => provider === slug() && setLog({ plays: [], more: false, everywhere: false }))
      .catch(() => toast(t("toast-history-clear-failed"), { failed: true }));
  });

  return (
    <Page root title={t("nav-history")} refresh={read} end={
      <>
        <Show when={log()?.plays.length}><IconButton icon="trash-2" size={20} label={t("history-clear")} onClick={clear} /></Show>
        <AccountButton />
      </>
    }>
      <Show when={log()} fallback={<Show when={error()} fallback={<Loading />}><Trouble error={error()} retry={() => void read()} /></Show>}>
        <For each={log()!.plays} fallback={
          <div class="middle"><Icon name="rotate-ccw-clock" size={30} class="dim" /><h2>{t("mobile-recents-empty-title")}</h2><p class="dim">{t("history-empty")}</p></div>
        }>
          {(played, index) => (
            <>
              <Show when={played.at && dayOf(played) !== dayOf(log()!.plays[index() - 1] ?? { track: played.track, at: null })}>
                <h2 class="section">{dayName(played.at!)}</h2>
              </Show>
              <TrackRow track={played.track} detail={[played.track.artists, played.at ? when(played.at) : ""].filter(Boolean).join(" · ")}
                place={played.at ? { played: { at: played.at, changed: () => void read() } } : undefined}
                onPlay={() => void player.play(tracks(), index())} />
            </>
          )}
        </For>
      </Show>
      <div ref={foot} class="foot"><Show when={older()}><Spinner /></Show></div>
    </Page>
  );
}
