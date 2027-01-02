import { t } from "../i18n";
import type { Progress } from "../state/downloads";

/** The arrow of a download in its circle. While the thing is on its way the circle is a ring that
 *  fills and the arrow falls through it, and once it is there the whole disc takes the colour. */
export function DownloadMark(props: { progress: Progress | null; size?: number; /** Whether screen readers hear how far it is. */ named?: boolean }) {
  const state = () => props.progress?.state.toLowerCase() ?? "idle";
  const share = () => (state() === "done" ? 1 : state() === "running" ? Math.max(0.03, props.progress!.share) : 0);
  return (
    <span class={`download-mark ${state()}`} style={{ "--size": `${props.size ?? 22}px` }}
      role={props.named ? "img" : undefined} aria-hidden={props.named ? undefined : "true"}
      aria-label={props.named && props.progress ? progressLine(props.progress) : undefined}>
      <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round">
        <circle class="disc" cx="12" cy="12" r="11" stroke="none" />
        <circle class="ring" cx="12" cy="12" r="10" />
        <circle class="arc" cx="12" cy="12" r="10" pathLength="1" style={{ "stroke-dashoffset": String(1 - share()) }} />
        <g class="well"><path class="arrow" d="M12 8v8M8 12l4 4 4-4" /></g>
      </svg>
    </span>
  );
}

/** How far something is, in words. */
export function progressLine(progress: Progress): string {
  switch (progress.state) {
    case "Waiting": return t("mobile-download-waiting");
    case "Running": return t("mobile-download-running", { percent: Math.floor(progress.share * 100) });
    case "Done": return t("filter-downloaded");
    case "Failed": return t("mobile-download-failed");
  }
}
