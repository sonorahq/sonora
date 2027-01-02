import { createMemo, createResource, For, Show } from "solid-js";
import { phone } from "../bridge";
import { core, type Track } from "../core";
import { t } from "../i18n";
import { accounts } from "../state/accounts";
import { downloadChanges, dropDownload, left, partsOf, type Progress, saveProgress, underway, type Underway } from "../state/downloads";
import { isThrough, saveJobs, type SaveJobNow, saves } from "../state/saves";
import { megabytes } from "../state/format";
import { open } from "../state/router";
import { itemMenu } from "../shell/menus";
import { Button, Empty, IconButton, Loading } from "../ui/controls";
import { Cover } from "../ui/cover";
import { DownloadMark, progressLine } from "../ui/download";
import { hold } from "../ui/gesture";
import { Page } from "../ui/page";
import { about, openItem, TrackList } from "../ui/rows";

/** Why nothing moves, in words, or nothing when it does. */
function stopped(pause: string | { Resting: { seconds: number } } | null | undefined): string | null {
  if (!pause) return null;
  if (typeof pause === "object") return t("downloads-paused", { seconds: pause.Resting.seconds });
  return t(pause === "Offline" ? "trouble-offline" : "mobile-downloads-wifi");
}

/** One thing that is, was or will be on the phone, with its ring. */
function Line(props: {
  name: string; cover: string | null; icon: string; status: string; progress: Progress;
  onOpen?: () => void; onHold?: () => void;
  /** Calls it off. Without it the ring is only looked at. */
  onStop?: () => void;
}) {
  return (
    <div class="download-line">
      <button class="row" ref={(element) => props.onHold && hold(element, () => props.onHold!())} onClick={() => props.onOpen?.()}>
        <div class="thumb"><Cover address={props.cover} icon={props.icon} /></div>
        <div class="grow">
          <div class="name clip">{props.name}</div>
          <div class="line dim clip">{props.status}</div>
        </div>
      </button>
      <Show when={props.onStop} fallback={<span class="icon-button"><DownloadMark progress={props.progress} size={26} /></span>}>
        <button class="icon-button press" aria-label={`${t(props.progress.state === "Done" ? "menu-remove-download" : "downloads-cancel")}: ${props.name}`} onClick={() => props.onStop!()}>
          <DownloadMark progress={props.progress} size={26} />
        </button>
      </Show>
    </div>
  );
}

function ItemLine(props: { one: Omit<Underway, "key"> }) {
  const shown = () => about(props.one.item);
  const progress = (): Progress => ({ state: props.one.state, share: props.one.state === "Done" ? 1 : props.one.share });
  const status = () => [
    props.one.state === "Running" && props.one.total > 1 && t("mobile-download-of", { done: props.one.done, total: props.one.total }),
    props.one.state === "Done" && props.one.total > 1 ? t("count-songs", { count: props.one.total }) : progressLine(progress()),
  ].filter(Boolean).join(" · ");
  return (
    <Line name={shown().name} cover={shown().cover} icon={shown().icon} status={status()} progress={progress()}
      onOpen={() => openItem(props.one.item)} onHold={() => itemMenu(props.one.item)}
      onStop={props.one.state === "Done" ? undefined : () => dropDownload(props.one.item)} />
  );
}

function SavedLine(props: { job: SaveJobNow }) {
  const progress = () => saveProgress(props.job.provider, props.job.kind, props.job.id)!;
  const status = () => {
    const { job } = props;
    if (isThrough(job)) return job.failed ? t("mobile-save-failed", { count: job.failed }) : t("mobile-save-there");
    return [job.total > 1 && job.share > 0 && t("mobile-download-of", { done: job.through, total: job.total }), progressLine(progress())].filter(Boolean).join(" · ");
  };
  const { provider, id, name, cover, kind } = props.job;
  return (
    <Line name={name} cover={cover} icon={kind === "Album" ? "disc-3" : kind === "Playlist" ? "list-music" : "music"} status={status()} progress={progress()}
      onOpen={() => open({ at: kind === "Album" ? "album" : kind === "Playlist" ? "playlist" : "song", provider, id, name, cover })} />
  );
}

/** Everything that is on its way to the phone, how far each is, and what is there. */
export function Downloads() {
  const [list] = createResource(() => [accounts().filter((one) => one.downloads).map((one) => one.slug), downloadChanges()] as const, async ([providers]) => {
    const all = await Promise.all(providers.map((provider) => core.downloads(provider).catch(() => null)));
    return {
      collections: all.flatMap((one) => one?.collections ?? []),
      songs: all.flatMap((one): Track[] => one?.songs ?? []),
    };
  });
  const [usage] = createResource(downloadChanges, () => core.downloadUsage());
  const idle = () => !underway().length && !saveJobs().length;
  const empty = () => idle() && !list.latest?.collections.length && !list.latest?.songs.length;
  const stuck = createMemo(() => underway().some((one) => one.state === "Failed") || !!left()?.pause);
  const providers = createMemo(() => new Set(underway().flatMap((one) => partsOf(one.item)?.provider ?? [])));
  const summary = () => stopped(left()?.pause) ?? (left()?.seconds ? t("downloads-eta", { minutes: Math.max(1, Math.round(left()!.seconds! / 60)) }) : "");
  return (
    <Page title={t("settings-group-downloads")} end={<IconButton icon="settings" size={21} label={t("settings-page-storage")} onClick={() => open({ at: "setting", page: "storage" })} />}>
      <Show when={left()}>
        <div class="download-sum arrives" classList={{ still: !!left()!.pause }}>
          <DownloadMark progress={{ state: left()!.pause ? "Waiting" : "Running", share: left()!.share }} size={60} />
          <div class="grow">
            <p class="download-percent">{t("mobile-download-running", { percent: Math.floor(left()!.share * 100) })}</p>
            <p class="dim small">{[t("downloads-left", { count: left()!.songs }), summary()].filter(Boolean).join(" · ")}</p>
          </div>
        </div>
      </Show>
      <Show when={underway().length}>
        <h2 class="section">{t("downloads-active")}</h2>
        <For each={underway()}>{(one) => <ItemLine one={one} />}</For>
        <div class="inset buttons">
          <Show when={stuck()}><Button label={t("trouble-retry")} onClick={() => providers().forEach((provider) => void core.retryDownloads(provider))} /></Show>
          <Button label={t("downloads-cancel-all")} onClick={() => providers().forEach((provider) => void core.cancelDownloads(provider))} />
        </div>
      </Show>
      <Show when={saveJobs().length}>
        <h2 class="section">{t("mobile-save-jobs")}</h2>
        <Show when={stopped(saves()?.waiting)}>{(why) => <p class="inset dim small">{why()}</p>}</Show>
        <For each={saveJobs()}>{(job) => <SavedLine job={job} />}</For>
        <Show when={saves()}><div class="inset buttons"><Button label={t("common-cancel")} onClick={() => void phone.cancelSaves()} /></div></Show>
      </Show>
      <Show when={list.latest} fallback={<Loading />}>
        <Show when={!empty()} fallback={<Empty icon="download" text={t("mobile-downloads-empty")} />}>
          <Show when={list.latest!.collections.length}>
            <h2 class="section">{t("filter-downloaded")}</h2>
            <For each={list.latest!.collections}>{(one) => <ItemLine one={one} />}</For>
          </Show>
          <Show when={list.latest!.songs.length}><h2 class="section">{t("nav-songs")}</h2><TrackList tracks={list.latest!.songs} /></Show>
          <p class="sum dim">{t("settings-space-used")} · {megabytes(usage.latest?.downloads ?? 0)}</p>
        </Show>
      </Show>
    </Page>
  );
}
