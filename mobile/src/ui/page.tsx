import { createSignal, onCleanup, onMount, Show, type JSX } from "solid-js";
import { t } from "../i18n";
import { back } from "../state/router";
import { IconButton, Spinner } from "./controls";
import { drag, rubber, scrolls } from "./gesture";

/** How far a page is pulled before it reads itself again. */
const PULL = 72;

/** A page: a bar that appears once the title scrolled under it, and a body that scrolls. */
export function Page(props: {
  title: string; children: JSX.Element;
  /** What stands at the end of the bar. */
  end?: JSX.Element;
  /** A first page has nothing to go back to. */
  root?: boolean;
  /** What a page with a picture draws in place of the large title. Its bar starts out clear. */
  hero?: JSX.Element;
  /** What stays under the title while the rest scrolls. */
  pinned?: JSX.Element;
  refresh?: () => Promise<unknown>;
}) {
  let header!: HTMLElement;
  let scroller!: HTMLDivElement;
  let pulled!: HTMLDivElement;
  let mark!: HTMLDivElement;
  const [titled, setTitled] = createSignal(false);
  const [refreshing, setRefreshing] = createSignal(false);

  onMount(() => {
    const look = () => {
      const bar = header.getBoundingClientRect().bottom;
      setTitled(scroller.scrollTop > 4 && mark.getBoundingClientRect().bottom < bar - 8);
    };
    scroller.addEventListener("scroll", look, { passive: true });

    if (!props.refresh) return;
    const pull = (distance: number, glide: boolean) => {
      pulled.style.transition = glide ? "height 320ms var(--glide)" : "none";
      pulled.style.height = `${distance}px`;
      pulled.style.setProperty("--turn", `${distance * 3}deg`);
    };
    onCleanup(drag(scroller, {
      claims: (direction, target) =>
        direction === "down" && scroller.scrollTop <= 0 && !refreshing() && !scrolls(target, scroller, "down"),
      move: (_, dy) => pull(Math.max(0, rubber(dy, 190)), false),
      end: (_, dy) => {
        if (rubber(dy, 190) < PULL) return pull(0, true);
        setRefreshing(true);
        pull(52, true);
        props.refresh!().catch(() => {}).finally(() => {
          setRefreshing(false);
          pull(0, true);
        });
      },
    }));
  });

  return (
    <>
      <header class="bar" classList={{ clear: !!props.hero, shared: !!props.pinned }} ref={header}>
        <Show when={!props.root} fallback={<span class="bar-space" />}>
          <IconButton icon="chevron-left" size={26} label={t("nav-back")} onClick={() => back()} class="disc" />
        </Show>
        <h1 class="clip" classList={{ seen: titled() }} aria-hidden={!titled()}>{props.title}</h1>
        <div class="bar-end">{props.end}</div>
      </header>
      <div class="scroller" data-scroller ref={scroller} classList={{ bleeds: !!props.hero }}>
        <div class="pull" ref={pulled} classList={{ busy: refreshing() }}><Spinner size={22} /></div>
        <Show when={props.hero} fallback={<h1 class="page-title" classList={{ first: props.root }} ref={mark}>{props.title}</h1>}>
          {props.hero}
          <div ref={mark} class="hero-mark" />
        </Show>
        <Show when={props.pinned}><div class="pinned" classList={{ stuck: titled() }}>{props.pinned}</div></Show>
        {props.children}
        <div class="page-end" />
      </div>
    </>
  );
}
