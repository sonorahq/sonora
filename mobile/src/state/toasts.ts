import { createSignal } from "solid-js";

export interface Toast { id: number; text: string; failed: boolean; action?: { label: string; run: () => void } }

const [list, setList] = createSignal<Toast[]>([]);
export const toasts = list;
/** The word that is fading. */
export const [leaving, setLeaving] = createSignal(0);
let ids = 0;

export function toast(text: string, options: { failed?: boolean; action?: Toast["action"] } = {}) {
  const one = { id: ++ids, text, failed: options.failed ?? false, action: options.action };
  // A phone has room for one. A new word takes the place of the last.
  setList([one]);
  setTimeout(() => dismiss(one.id), one.action ? 6000 : 3200);
}

/** Lets a word fade before it goes. */
export function dismiss(id: number) {
  setLeaving(id);
  setTimeout(() => setList((toasts) => toasts.filter((one) => one.id !== id)), 220);
}
