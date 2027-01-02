import { createSignal, type Accessor } from "solid-js";

/** A signal kept on the phone under `key`, for what only the interface cares about. */
export function remembered<T>(key: string, first: T): [Accessor<T>, (value: T) => void] {
  const stored = localStorage.getItem(key);
  let start = first;
  try {
    if (stored !== null) start = JSON.parse(stored) as T;
  } catch {
    localStorage.removeItem(key);
  }
  const [value, set] = createSignal<T>(start);
  return [value, (next) => {
    localStorage.setItem(key, JSON.stringify(next));
    set(() => next);
  }];
}
