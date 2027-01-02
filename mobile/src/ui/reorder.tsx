// Lists whose rows are carried to another place by their handle.
import { createSignal, onCleanup, onMount, Show } from "solid-js";
import { t } from "../i18n";
import { drag } from "./gesture";
import { Icon } from "./icon";
import { raise, SheetRow } from "./sheet";

/** How close to an end of the list a carried row scrolls it, and by how many pixels a frame at most. */
const EDGE = 96;
const SPEED = 15;
/** How long a row that was let go takes to its place, in milliseconds. */
const LANDING = 200;

/** Follows a row in hand. `row` is the height of each, and `move` puts one in another's place. */
export function reorder(list: { row: number; count: () => number; move: (from: number, to: number) => void }) {
  /** The row in hand, how far it was moved and the place it would land in. */
  const [carried, setCarried] = createSignal<{ from: number; dy: number; to: number; landing?: boolean } | null>(null);
  const shift = (index: number) => {
    const held = carried();
    if (!held) return 0;
    if (index === held.from) return held.dy;
    if (index > held.from && index <= held.to) return -list.row;
    if (index < held.from && index >= held.to) return list.row;
    return 0;
  };
  /** What a row is styled with: `moved` is its transform and the names say what it is doing. */
  const row = (index: number) => ({
    carried: carried()?.from === index, landing: !!carried()?.landing, parting: carried() !== null,
    moved: shift(index) ? `translateY(${shift(index)}px)` : undefined,
  });

  const places = (index: number) => raise((sheet) => {
    const to = (place: number) => () => { sheet.close(); list.move(index, place); };
    const last = list.count() - 1;
    return (
      <>
        <Show when={index > 0}>
          <SheetRow icon={<Icon name="list-start" size={21} />} label={t("mobile-move-top")} onClick={to(0)} />
          <SheetRow icon={<Icon name="chevron-up" size={21} />} label={t("mobile-move-up")} onClick={to(index - 1)} />
        </Show>
        <Show when={index < last}>
          <SheetRow icon={<Icon name="chevron-down" size={21} />} label={t("mobile-move-down")} onClick={to(index + 1)} />
          <SheetRow icon={<Icon name="list-end" size={21} />} label={t("mobile-move-bottom")} onClick={to(last)} />
        </Show>
      </>
    );
  });

  /** The handle of a row. It is dragged, and a tap offers the same by name. */
  const Handle = (props: { index: number }) => {
    let grip!: HTMLButtonElement;
    onMount(() => {
      let frame = 0;
      let scroller: HTMLElement | null = null;
      let [from, top, way, begun] = [0, 0, 0, 0];
      const follow = () => {
        const dy = way + (scroller ? scroller.scrollTop - begun : 0);
        const to = Math.min(list.count() - 1, Math.max(0, from + Math.round(dy / list.row)));
        setCarried({ from, dy, to });
      };
      const creep = () => {
        frame = requestAnimationFrame(creep);
        if (!scroller) return;
        const box = scroller.getBoundingClientRect();
        const at = top + way;
        const over = at < box.top + EDGE ? at - box.top - EDGE : Math.max(0, at - Math.min(box.bottom, innerHeight - EDGE) + EDGE);
        if (!over) return;
        scroller.scrollTop += Math.max(-1, Math.min(1, over / EDGE)) * SPEED;
        follow();
      };
      const stop = drag(grip, {
        claims: (direction) => (direction === "up" || direction === "down") && !carried(),
        start: () => {
          navigator.vibrate?.(8);
          scroller = grip.closest<HTMLElement>("[data-scroller], .queue, .sheet-body");
          const box = grip.getBoundingClientRect();
          [from, top, way, begun] = [props.index, box.top + box.height / 2, 0, scroller?.scrollTop ?? 0];
          follow();
          frame = requestAnimationFrame(creep);
        },
        move: (_, dy) => { way = dy; follow(); },
        end: () => {
          cancelAnimationFrame(frame);
          const held = carried();
          if (!held) return;
          setCarried({ ...held, dy: (held.to - held.from) * list.row, landing: true });
          setTimeout(() => {
            setCarried(null);
            if (held.to !== held.from) list.move(held.from, held.to);
          }, LANDING);
        },
      });
      onCleanup(() => { cancelAnimationFrame(frame); stop(); });
    });
    return (
      <button type="button" class="handle dim" ref={grip} data-own-drag aria-label={t("mobile-move")}
        onClick={(event) => { event.stopPropagation(); places(props.index); }}>
        <Icon name="grip-vertical" size={20} />
      </button>
    );
  };
  return { carried, row, Handle };
}
