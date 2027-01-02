// Touches that follow the finger. Every drag of the app goes through `drag`, which settles early what
// a touch is, so a swipe never fights the page's own scrolling.

export interface Drag {
  /** Whether the first movement, in the direction it goes, is this drag's to take. */
  claims: (direction: "left" | "right" | "up" | "down", target: Element) => boolean;
  start?: () => void;
  /** The way since the start, in pixels. */
  move: (dx: number, dy: number) => void;
  /** The way at the end and how fast it went there, in pixels per millisecond. */
  end: (dx: number, dy: number, vx: number, vy: number) => void;
  /** The system or a second finger broke it off, and nothing it was about to do may happen. Without
   *  this it ends where it began. */
  cancel?: () => void;
}

/** How far a finger moves before its touch counts as a drag. */
const SLOP = 7;
/** Movement older than this says nothing about how fast the finger left. */
const RECENT = 80;

interface Point { x: number; y: number; at: number }

/** Follows drags on `element` until the returned function is called. A mouse counts as a finger. */
export function drag(element: HTMLElement, on: Drag): () => void {
  let from: Point | null = null;
  let taken = false;
  let trail: Point[] = [];

  // The time is the one of the touch itself, so a frame that took long does not look like a rest.
  const begin = (x: number, y: number, at: number) => {
    from = { x, y, at };
    trail = [from];
    taken = false;
  };
  /** Whether the movement belongs to this drag and the page must not scroll for it. */
  const go = (x: number, y: number, at: number, target: Element): boolean => {
    if (!from) return false;
    const dx = x - from.x;
    const dy = y - from.y;
    if (!taken) {
      if (Math.hypot(dx, dy) < SLOP) return false;
      const direction = Math.abs(dx) > Math.abs(dy)
        ? (dx > 0 ? "right" : "left")
        : (dy > 0 ? "down" : "up");
      if (!on.claims(direction, target)) {
        from = null;
        return false;
      }
      taken = true;
      // The drag starts where the slop ends rather than where it was noticed. A quick flick may be
      // one single movement, and all of its way has to count.
      const slop = SLOP / Math.hypot(dx, dy);
      from = { x: from.x + dx * slop, y: from.y + dy * slop, at: from.at };
      trail = [from, { x, y, at }];
      on.start?.();
      on.move(x - from.x, y - from.y);
      return true;
    }
    trail.push({ x, y, at });
    if (trail.length > 12) trail.shift();
    on.move(dx, dy);
    return true;
  };
  const finish = (event: Event) => {
    if (from && taken) {
      const last = trail.at(-1)!;
      const now = event.timeStamp;
      const first = trail.find((point) => now - point.at < RECENT && point !== last) ?? trail.at(-2) ?? last;
      const time = Math.max(last.at - first.at, 1);
      const still = first === last || now - last.at > RECENT;
      on.end(last.x - from.x, last.y - from.y,
        still ? 0 : (last.x - first.x) / time, still ? 0 : (last.y - first.y) / time);
      swallowClick();
    }
    from = null;
    taken = false;
  };

  const breakOff = () => {
    if (from && taken) on.cancel ? on.cancel() : on.end(0, 0, 0, 0);
    from = null;
    taken = false;
  };

  const touchStart = (event: TouchEvent) => {
    if (event.touches.length > 1) return breakOff();
    begin(event.touches[0].clientX, event.touches[0].clientY, event.timeStamp);
  };
  const touchMove = (event: TouchEvent) => {
    const touch = event.touches[0];
    if (go(touch.clientX, touch.clientY, event.timeStamp, event.target as Element)) {
      if (event.cancelable) event.preventDefault();
      event.stopPropagation();
    }
  };
  let letGo = () => {};
  const mouseDown = (event: MouseEvent) => {
    if (event.button !== 0) return;
    letGo();
    begin(event.clientX, event.clientY, event.timeStamp);
    const move = (moved: MouseEvent) => go(moved.clientX, moved.clientY, moved.timeStamp, event.target as Element);
    const up = (left: MouseEvent) => {
      letGo();
      finish(left);
    };
    letGo = () => {
      removeEventListener("mousemove", move);
      removeEventListener("mouseup", up);
    };
    addEventListener("mousemove", move);
    addEventListener("mouseup", up);
  };

  element.addEventListener("touchstart", touchStart, { passive: true });
  element.addEventListener("touchmove", touchMove, { passive: false });
  element.addEventListener("touchend", finish);
  element.addEventListener("touchcancel", breakOff);
  element.addEventListener("mousedown", mouseDown);
  return () => {
    letGo();
    from = null;
    element.removeEventListener("touchstart", touchStart);
    element.removeEventListener("touchmove", touchMove);
    element.removeEventListener("touchend", finish);
    element.removeEventListener("touchcancel", breakOff);
    element.removeEventListener("mousedown", mouseDown);
  };
}

/** Keeps the click that follows a drag or a long press from pressing what is under the finger. */
function swallowClick() {
  const swallow = (event: Event) => {
    event.stopPropagation();
    event.preventDefault();
  };
  addEventListener("click", swallow, { capture: true, once: true });
  setTimeout(() => removeEventListener("click", swallow, true), 60);
}

/** How long a finger rests before it asks for a menu. */
const HOLD = 420;

/** Calls `held` once a finger rests on `element`, and keeps its release from pressing anything. */
export function hold(element: HTMLElement, held: () => void) {
  let timer = 0;
  let at = { x: 0, y: 0 };
  let fired = false;
  const stop = () => {
    clearTimeout(timer);
    element.classList.remove("held");
  };
  element.addEventListener("pointerdown", (event) => {
    at = { x: event.clientX, y: event.clientY };
    fired = false;
    stop();
    if (event.button !== 0) return;
    timer = window.setTimeout(() => {
      fired = true;
      element.classList.remove("held");
      navigator.vibrate?.(12);
      held();
    }, HOLD);
    element.classList.add("held");
  });
  element.addEventListener("pointermove", (event) => {
    if (Math.hypot(event.clientX - at.x, event.clientY - at.y) > SLOP) stop();
  });
  element.addEventListener("pointerup", () => {
    stop();
    if (fired) swallowClick();
  });
  element.addEventListener("pointercancel", stop);
  // A mouse, and a keyboard's menu key, ask for the same menu in their own way.
  element.addEventListener("contextmenu", (event) => {
    event.preventDefault();
    if (!fired && (event as PointerEvent).pointerType !== "touch") held();
  });
}

/** How far something past its end follows the finger, as an iPhone's lists do. */
export function rubber(distance: number, room: number): number {
  const way = Math.abs(distance);
  return Math.sign(distance) * (1 - 1 / ((way * 0.55) / room + 1)) * room;
}

/** Whether something between `target` and `edge` can still scroll that way itself. */
export function scrolls(target: Element, edge: Element, direction: "left" | "right" | "up" | "down") {
  for (let at: Element | null = target; at && at !== edge; at = at.parentElement) {
    const sideways = direction === "left" || direction === "right";
    const room = sideways ? at.scrollWidth - at.clientWidth : at.scrollHeight - at.clientHeight;
    if (room <= 1) continue;
    const flow = getComputedStyle(at)[sideways ? "overflowX" : "overflowY"];
    if (flow !== "auto" && flow !== "scroll") continue;
    const now = sideways ? at.scrollLeft : at.scrollTop;
    if (direction === "right" || direction === "down" ? now > 0 : now < room - 1) return true;
  }
  return false;
}
