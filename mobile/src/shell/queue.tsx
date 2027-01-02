import { createMemo, For, Show } from "solid-js";
import { core, type Queued } from "../core";
import { t } from "../i18n";
import { playback, player, queue } from "../state/player";
import { Empty } from "../ui/controls";
import { Icon } from "../ui/icon";
import { reorder } from "../ui/reorder";
import { TrackRow } from "../ui/rows";

const ROW = 60;
/** More than anybody scrolls through by hand, so a long queue does not draw thousands of rows. */
const SHOWN = 120;

/** The songs to come. They are moved by their handle and taken out by their menu. */
export function Queue() {
  const coming = createMemo(() => queue().upcoming.slice(0, SHOWN));
  const places = reorder({
    row: ROW, count: () => coming().length, at: (index) => coming()[index]?.uid,
    // The core counts the gaps between the songs, and one below the row's own is a place further.
    move: (from, to) => void core.moveUpcoming(from, to > from ? to + 1 : to),
  });
  const heading = (index: number) => {
    const [here, before] = [coming()[index], coming()[index - 1]];
    if (before?.reason === here.reason) return null;
    if (here.reason === "Asked") return t("queue-next-in-queue");
    if (here.reason === "Similar") return t("queue-similar");
    return queue().source ? `${t("queue-from")} ${queue().source!.name}` : t("queue-up-next");
  };
  return (
    <div class="queue sheet-body">
      <div class="queue-head">
        <h2>{t("queue-up-next")}</h2>
        <button class="chip press" aria-pressed={playback.autoplay} onClick={() => void player.autoplay(!playback.autoplay)}>
          <Icon name="sparkles" size={15} />{t("queue-radio")}
        </button>
        <Show when={coming().length}>
          <button class="chip press" onClick={() => void core.clearUpcoming()}>{t("queue-clear")}</button>
        </Show>
      </div>
      <For each={coming()} fallback={<Empty icon="list-music" text={t("queue-empty")} />}>
        {(queued: Queued, index) => (
          <div class="queue-row" classList={{ carried: places.row(index()).carried, landing: places.row(index()).landing, parting: places.row(index()).parting }}>
            <Show when={heading(index())}>{(text) => <h3 class="dim clip">{text()}</h3>}</Show>
            <div style={{ transform: places.row(index()).moved }}>
              <TrackRow track={queued.track} place={{ queued: queued.uid }} onPlay={() => void player.jump(queued.uid)} end={<places.Handle index={index()} />} />
            </div>
          </div>
        )}
      </For>
    </div>
  );
}
