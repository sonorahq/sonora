// Sheets that rise from the bottom edge. One rests at the height its content asks for, grows when it
// is dragged up and leaves when it is dragged down or something beside it is tapped.
import { createSignal, For, onCleanup, onMount, type Component, type JSX } from "solid-js";
import { t } from "../i18n";
import { drag, rubber, scrolls } from "./gesture";

interface Open {
  id: number; content: Component<{ close: () => void }>; leave?: () => void;
  /** What had the focus before, which gets it back. */
  from: Element | null;
}
const [sheets, setSheets] = createSignal<Open[]>([]);
let ids = 0;

/** Raises a sheet over the page. `close` inside it, back and a drag down all put it away. */
export function raise(content: Open["content"]) {
  const from = document.activeElement;
  setSheets((open) => [...open, { id: ++ids, content, from }]);
}
/** Whether a sheet lies over the page, which then takes neither focus nor keys. */
export const raised = () => sheets().length > 0;

/** Puts the sheet on top away, or answers false when there is none. */
export function lowerTop(): boolean {
  const top = sheets().at(-1);
  top?.leave?.();
  return top !== undefined;
}

export const Sheets = () => <For each={sheets()}>{(sheet) => <Sheet sheet={sheet} />}</For>;

/** How much of the screen a sheet takes at rest and grown, at most. */
const REST = 0.62;
const GROWN = 0.93;
/** How fast a flick is, in pixels per millisecond, to settle a sheet whatever its place. */
const FLICK = 0.45;

function Sheet(props: { sheet: Open }) {
  let veil!: HTMLDivElement;
  let panel!: HTMLDivElement;
  let body!: HTMLDivElement;
  let rest = 0;
  let grown = 0;
  /** How much of the sheet shows, in pixels. */
  let shown = 0;
  let leaving = false;

  const place = (height: number, glide: boolean) => {
    shown = height;
    const time = glide ? "var(--glide-time) var(--glide)" : "0s";
    panel.style.transition = `transform ${time}`;
    veil.style.transition = `opacity ${time}`;
    panel.style.transform = `translateY(${grown - height}px)`;
    veil.style.opacity = String(Math.min(1, Math.max(0, height / rest)));
  };
  const measure = () => {
    const screen = innerHeight;
    const whole = panel.firstElementChild!.getBoundingClientRect().height + body.scrollHeight;
    rest = Math.min(whole, screen * REST);
    // One that shows all of itself still gives a little, so the handle never feels stuck.
    grown = Math.min(Math.max(whole, rest), screen * GROWN);
    panel.style.height = `${grown}px`;
    body.style.paddingBottom = `calc(${Math.max(0, grown - shown)}px + var(--inset-bottom) + 12px)`;
  };
  const settle = (height: number) => {
    place(height, true);
    body.style.paddingBottom = `calc(${Math.max(0, grown - height)}px + var(--inset-bottom) + 12px)`;
  };
  const close = () => {
    if (leaving) return;
    leaving = true;
    place(0, true);
    veil.style.pointerEvents = "none";
    setTimeout(() => {
      setSheets((open) => open.filter((one) => one !== props.sheet));
      // A field would bring the keyboard up again, and a sheet that came after this one keeps the focus.
      const { from } = props.sheet;
      if (from instanceof HTMLElement && !from.matches("input") && (document.activeElement ?? document.body) === document.body) {
        from.focus({ preventScroll: true });
      }
    }, 380);
  };
  props.sheet.leave = close;

  onMount(() => {
    shown = 0;
    measure();
    place(0, false);
    // The panel has to be laid out below the edge once before it can glide in.
    panel.getBoundingClientRect();
    settle(rest);
    panel.focus({ preventScroll: true });

    // What loads later grows the sheet, unless the listener already chose a height.
    const resized = new ResizeObserver(() => {
      if (leaving) return;
      const resting = Math.abs(shown - rest) < 2;
      measure();
      if (resting) settle(rest);
    });
    for (const child of body.children) resized.observe(child);

    let from = 0;
    const stop = drag(panel, {
      claims: (direction, target) => {
        if (direction === "left" || direction === "right" || leaving) return false;
        if ((target as HTMLElement).closest("input[type=range], [data-own-drag]")) return false;
        if (!body.contains(target)) return true;
        // Inside the content a drag up first grows the sheet, and one down first scrolls back.
        if (direction === "up") return shown < grown - 1;
        return !scrolls(target, panel, "down");
      },
      start: () => (from = shown),
      move: (_, dy) => {
        const height = from - dy;
        place(height > grown ? grown + rubber(height - grown, 60) : Math.max(0, height), false);
      },
      end: (_, dy, __, vy) => {
        const height = from - dy;
        if (vy > FLICK) return height > rest + 40 && vy < 1.6 ? settle(rest) : close();
        if (vy < -FLICK) return settle(grown);
        if (height < rest * 0.6) return close();
        settle(height > (rest + grown) / 2 ? grown : rest);
      },
    });
    onCleanup(() => {
      stop();
      resized.disconnect();
    });
  });

  const Content = props.sheet.content;
  return (
    <div class="sheet-layer" inert={sheets().at(-1) !== props.sheet}>
      <div class="veil" ref={veil} onClick={close} />
      <div class="sheet" ref={panel} role="dialog" aria-modal="true" tabindex="-1">
        <button class="grip" aria-label={t("common-dismiss")} onClick={close}><i /></button>
        <div class="sheet-body" ref={body}><div><Content close={close} /></div></div>
      </div>
    </div>
  );
}

/** A row of a sheet: what it does, and optionally where that leads. */
export function SheetRow(props: {
  icon?: JSX.Element; label: string; detail?: string; onClick: () => void; end?: JSX.Element; danger?: boolean; disabled?: boolean;
}) {
  return (
    <button class="sheet-row" classList={{ danger: props.danger }} disabled={props.disabled} onClick={() => props.onClick()}>
      {props.icon}
      <span class="grow">
        <span class="clip block">{props.label}</span>
        {props.detail && <span class="clip block dim small">{props.detail}</span>}
      </span>
      {props.end}
    </button>
  );
}

/** Asks before something that cannot be undone. */
export function confirm(title: string, detail: string, action: string, run: () => void) {
  raise((props) => (
    <div class="sheet-form">
      <h2>{title}</h2>
      <p class="dim">{detail}</p>
      <button class="button danger press" onClick={() => { props.close(); run(); }}>{action}</button>
      <button class="button press" onClick={props.close}>{t("common-cancel")}</button>
    </div>
  ));
}
