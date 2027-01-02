// A tab's pages, one over the other. A page slides in from the side over the one below, which gives
// way a little and darkens, and a swipe from the edge takes it back out, as on an iPhone.
import { createEffect, createSignal, For, on, onCleanup, onMount, type JSX } from "solid-js";
import { dropTop, playerOpen, slidesWith, stacks, tab, wantsToStay, type Entry, type Tab } from "../state/router";
import { drag } from "./gesture";

/** How far the page below gives way, as a share of the width. */
const PARALLAX = 0.28;
const SHADE = 0.32;
/** How close to the edge a swipe back starts. */
const EDGE = 44;

export function Stack(props: { tab: Tab; page: (entry: Entry) => JSX.Element }) {
  let root!: HTMLDivElement;
  const entries = () => stacks[props.tab];
  /** Whether a page is on its way, while the one below has to be drawn too. */
  const [moving, setMoving] = createSignal(false);
  /** Counts the slides, so one that was overtaken ends nothing. */
  let slide = 0;

  const layers = () => Array.from(root.children) as HTMLElement[];
  const sides = () => (document.documentElement.dir === "rtl" ? -1 : 1);
  /** Puts the top page `out` of the way, from 0 on screen to 1 past the edge. `glide` names the
   *  motion it takes there: the one after a tap, or the one that carries on from a finger. */
  const place = (out: number, glide?: "page" | "glide") => {
    const [top, below] = [layers().at(-1), layers().at(-2)];
    if (!top || !below) return;
    const how = `var(--page-time) var(--${glide})`;
    const transition = glide ? `transform ${how}, opacity ${how}` : "none";
    const shade = below.lastElementChild as HTMLElement;
    for (const element of [top, below, shade]) element.style.transition = transition;
    top.style.transform = `translate3d(${out * 100 * sides()}%, 0, 0)`;
    below.style.transform = `translate3d(${(out - 1) * PARALLAX * 100 * sides()}%, 0, 0)`;
    shade.style.opacity = String((1 - out) * SHADE);
  };
  /** Glides the top page `out` and calls `done` once it is really there. A clock would not do: a
   *  page that takes long to build would be cut off on its way. */
  const settle = async (out: number, glide: "page" | "glide", done?: () => void) => {
    const mine = ++slide;
    setMoving(true);
    if (glide === "page") {
      // Both pages are drawn where they start before either moves, however long that takes.
      place(1 - out);
      await new Promise((drawn) => requestAnimationFrame(() => requestAnimationFrame(drawn)));
      if (mine !== slide) return;
    }
    root.getBoundingClientRect();
    place(out, glide);
    await Promise.allSettled(layers().slice(-2).flatMap((layer) => layer.getAnimations()).map((motion) => motion.finished));
    if (mine !== slide) return;
    done?.();
    for (const layer of layers()) layer.style.transform = layer.style.transition = "";
    setMoving(false);
  };
  let going = false;
  /** Whether a finger has the page. One that is sent away from under it is not the finger's any more. */
  let held = false;
  const leave = (glide: "page" | "glide" = "page") => {
    if (going || entries().length < 2) return;
    going = true;
    const from = held ? "glide" : glide;
    held = false;
    void settle(1, from, () => {
      dropTop(props.tab);
      going = false;
    });
  };
  slidesWith(props.tab, leave);

  createEffect(on(() => entries().length, (now, before) => {
    if (before === undefined || now <= before) return;
    going = held = false;
    void settle(0, "page");
  }));

  onMount(() => {
    let startX = 0;
    const note = (event: TouchEvent | MouseEvent) => {
      startX = "touches" in event ? event.touches[0].clientX : event.clientX;
      if (sides() < 0) startX = innerWidth - startX;
    };
    root.addEventListener("touchstart", note, { passive: true });
    root.addEventListener("mousedown", note);
    const stop = drag(root, {
      claims: (direction) =>
        direction === (sides() > 0 ? "right" : "left") && startX < EDGE && entries().length > 1 && !going && !playerOpen() && !wantsToStay(props.tab),
      start: () => {
        slide++;
        held = true;
        setMoving(true);
      },
      move: (dx) => held && place(Math.min(1, Math.max(0, (dx * sides()) / innerWidth))),
      end: (dx, _, vx) => {
        if (!held) return;
        held = false;
        const speed = vx * sides();
        if (speed > 0.35 || (speed > -0.2 && (dx * sides()) / innerWidth > 0.42)) return leave("glide");
        void settle(0, "glide");
      },
    });
    onCleanup(stop);
  });

  return (
    <div class="stack" data-tab={props.tab} classList={{ away: tab() !== props.tab }} ref={root} inert={tab() !== props.tab}>
      <For each={entries()}>
        {(entry, index) => {
          const depth = () => entries().length - 1 - index();
          return (
            <section
              class="page"
              classList={{ asleep: depth() > (moving() ? 1 : 0), over: index() > 0 }}
              inert={depth() > 0}
            >
              {props.page(entry)}
              <div class="shade" />
            </section>
          );
        }}
      </For>
    </div>
  );
}
