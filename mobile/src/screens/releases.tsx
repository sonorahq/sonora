import { createEffect, createResource, createSignal, For, on, Show } from "solid-js";
import { core, type ReleaseFilter, type ReleasePeriod, type ReleaseStep } from "../core";
import { t } from "../i18n";
import { AccountButton } from "../shell/account";
import { account, slug } from "../state/accounts";
import { releaseKind } from "../state/format";
import { remembered } from "../state/remembered";
import { Button, Empty, Loading } from "../ui/controls";
import { Page } from "../ui/page";
import { Card } from "../ui/rows";

const KINDS: Record<ReleaseFilter, string> = {
  Albums: "releases-filter-albums", Singles: "releases-filter-singles",
  Compilations: "releases-filter-compilations", AppearsOn: "releases-filter-appears-on",
};
const [kinds, setKinds] = remembered<ReleaseFilter[]>("releases", ["Albums", "Singles"]);

function period(period: ReleasePeriod): string {
  if (period === "ThisWeek") return t("releases-this-week");
  if (period === "LastWeek") return t("releases-last-week");
  const { year, month } = period.Month;
  return year === new Date().getFullYear() ? t("releases-month", { month }) : t("releases-month-year", { month, year: String(year) });
}

export function Releases() {
  const [steps, setSteps] = createSignal(0);
  const [failed, setFailed] = createSignal(false);
  const [feed] = createResource(() => slug() ? [slug(), kinds(), steps()] as const : undefined,
    ([slug, kinds]) => core.releaseFeed(slug, kinds));
  const read = async (step: ReleaseStep) => {
    setFailed(false);
    const changed = () => setSteps((count) => count + 1);
    await core.readReleases(slug(), step, changed).catch(() => setFailed(true));
    changed();
  };
  /** Opens the feed of an account, with the guest appearances where they were asked for before. */
  const start = async (of: string) => {
    await read("Open");
    if (of === slug() && !failed() && kinds().includes("AppearsOn")) await read("Appearances");
  };
  createEffect(on(() => [slug(), account()?.away] as const, ([slug]) => slug && void start(slug)));

  const toggle = (kind: ReleaseFilter) => {
    setKinds(kinds().includes(kind) ? kinds().filter((one) => one !== kind) : [...kinds(), kind]);
    // Guest appearances take a question for every artist, so they are read once they are wanted.
    if (kind === "AppearsOn" && kinds().includes(kind)) void read("Appearances");
  };
  const none = () => {
    if (!account()?.authenticated) return "releases-guest";
    if (!feed.latest!.supported) return "releases-unsupported";
    if (failed()) return "releases-not-loaded";
    if (feed.latest!.any) return "releases-filtered";
    return feed.latest!.followed ? "releases-empty" : "releases-no-artists";
  };
  return (
    <Page root title={t("nav-releases")} end={<AccountButton />} refresh={() => read("Refresh")} pinned={
      <div class="chips" role="group" aria-label={t("releases-filters")}>
        <For each={Object.keys(KINDS) as ReleaseFilter[]}>
          {(kind) => <button class="chip press" aria-pressed={kinds().includes(kind)} onClick={() => toggle(kind)}>{t(KINDS[kind])}</button>}
        </For>
      </div>
    }>
      <Show when={feed.latest} fallback={<Loading />}>
        <Show when={feed.latest!.loading && feed.latest!.followed}>
          <div class="progress"><p class="dim small">{t("releases-checking", { done: feed.latest!.answered, total: feed.latest!.followed })}</p>
            <div class="track"><i class="fill" style={{ transform: `scaleX(${feed.latest!.answered / feed.latest!.followed})` }} /></div></div>
        </Show>
        <For each={feed.latest!.groups} fallback={<Show when={!feed.latest!.loading} fallback={<Loading />}><Empty icon="sparkles" text={t(none())} /></Show>}>
          {(group) => (
            <>
              <h2 class="section">{period(group.period)}</h2>
              <div class="grid">
                <For each={group.releases}>
                  {(album) => <Card item={{ Album: { album } }} detail={t("mobile-releases-by-week", { name: album.artists, kind: releaseKind(album.kind) })} />}
                </For>
              </div>
            </>
          )}
        </For>
        <Show when={feed.latest!.incomplete && !feed.latest!.loading}>
          <div class="middle"><p class="dim">{t("releases-incomplete")}</p><Button label={t("trouble-retry")} onClick={() => void read("Retry")} /></div>
        </Show>
        <Show when={feed.latest!.more && feed.latest!.groups.length && !feed.latest!.loading}>
          <div class="middle"><Button label={t("releases-load-more")} onClick={() => void read("Older")} /></div>
        </Show>
      </Show>
    </Page>
  );
}
