import { createEffect, createMemo, createResource, createSignal, For, on, onCleanup, onMount, Show } from "solid-js";
import { core, type LyricsAnswer, type LyricsLine, type Track } from "../core";
import { t } from "../i18n";
import { smoothly } from "../motion";
import { playback, player, position } from "../state/player";
import { Empty, IconButton, Loading } from "../ui/controls";

/** How long the sheet leaves the lines alone after the listener scrolled them. */
const LEFT_ALONE = 4000;

/** The lyrics of a song, which follow it while it plays. A tap on a line goes there. */
export function Lyrics(props: { track: Track }) {
  const [early, setEarly] = createSignal<LyricsAnswer | null>(null);
  let asks = 0;
  onCleanup(() => asks++);
  const [answer] = createResource(() => props.track, (track) => {
    const mine = ++asks;
    setEarly(null);
    return core.lyrics(track.provider, track.id, ({ value }) => mine === asks && setEarly(value));
  });
  const [preferences] = createResource(() => core.lyricsPreferences());
  const sheet = createMemo(() => {
    const found = (answer.state === "ready" ? answer() : null) ?? early();
    return found && typeof found === "object" ? found.Found.lyrics : null;
  });
  return (
    <Show when={sheet()} keyed fallback={
      <Show when={answer.state !== "pending"} fallback={<Loading />}>
        <Empty icon="mic-off" text={t(answer.error ? "lyrics-failed" : answer() === "Instrumental" ? "lyrics-instrumental" : "lyrics-missing")} />
      </Show>
    }>
      {(lyrics) => {
        let root!: HTMLDivElement;
        const [at, setAt] = createSignal(-1);
        const [alone, setAlone] = createSignal(false);
        let rest = 0;
        let clock = 0;
        const follow = (glide: boolean) => {
          const line = root.querySelector<HTMLElement>(".lyric.sung");
          if (!line) return;
          const top = line.offsetTop - root.clientHeight * 0.3;
          root.scrollTo({ top, behavior: glide ? smoothly() : "instant" });
        };
        onMount(() => {
          if (!lyrics.synced) return;
          const look = () => {
            const now = position() + 120;
            let found = -1;
            for (let index = 0; index < lyrics.lines.length && lyrics.lines[index].startMs <= now; index++) found = index;
            setAt(found);
            clock = requestAnimationFrame(look);
          };
          look();
          requestAnimationFrame(() => follow(false));
          const leave = () => {
            setAlone(true);
            clearTimeout(rest);
            rest = window.setTimeout(() => { setAlone(false); follow(true); }, LEFT_ALONE);
          };
          root.addEventListener("touchmove", leave, { passive: true });
          root.addEventListener("wheel", leave, { passive: true });
        });
        onCleanup(() => { cancelAnimationFrame(clock); clearTimeout(rest); });
        createEffect(on(at, () => !alone() && follow(true), { defer: true }));
        return (
          <div class="lyrics" ref={root} classList={{ synced: lyrics.synced, blurred: !alone() && preferences()?.blur }} style={{ "--lyrics-scale": (preferences()?.scale ?? 100) / 100 }}>
            <For each={lyrics.lines}>
              {(line, index) => <Line line={line} sung={at() === index()} past={index() < at()} synced={lyrics.synced} karaoke={preferences()?.karaoke ?? true} />}
            </For>
            <footer class="dim">
              <p>{t("lyrics-source", { source: lyrics.source })}</p>
              <Show when={lyrics.writers.length}><p>{t("lyrics-writers", { writers: lyrics.writers.join(", ") })}</p></Show>
            </footer>
            <Show when={alone() && lyrics.synced}>
              <IconButton class="follow" icon="audio-lines" label={t("lyrics-follow")} onClick={() => { clearTimeout(rest); setAlone(false); follow(true); }} />
            </Show>
          </div>
        );
      }}
    </Show>
  );
}

function Line(props: { line: LyricsLine; sung: boolean; past: boolean; synced: boolean; karaoke: boolean }) {
  let root!: HTMLButtonElement;
  const worded = () => props.karaoke && props.line.words.length > 0;
  // Only the line being sung is drawn word by word, and only while the song runs.
  createEffect(() => {
    if (!props.sung || !worded()) return;
    const words = [...root.querySelectorAll<HTMLElement>("[data-word]")];
    const running = playback.status === "Playing";
    let frame = 0;
    const draw = () => {
      const now = position();
      props.line.words.forEach((word, index) => {
        const share = Math.min(1, Math.max(0, (now - word.startMs) / Math.max(1, word.endMs - word.startMs)));
        words[index]?.style.setProperty("--sung", `${share * 100}%`);
      });
      if (running) frame = requestAnimationFrame(draw);
    };
    draw();
    onCleanup(() => cancelAnimationFrame(frame));
  });
  return (
    <button ref={root} class="lyric" dir="auto" disabled={!props.synced}
      classList={{ sung: props.sung, past: props.past, counter: props.line.counter, worded: worded() }}
      onClick={() => void player.seek(props.line.startMs)}>
      <Show when={worded()} fallback={props.line.text || "♪"}>
        <For each={props.line.words}>{(word) => <span data-word>{word.text}</span>}</For>
      </Show>
      <Show when={props.line.under}><small>{props.line.under!.text}</small></Show>
      <For each={props.line.backing}>{(lane) => <small>{lane.text}</small>}</For>
    </button>
  );
}
