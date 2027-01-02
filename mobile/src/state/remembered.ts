import { createSignal, type Accessor } from "solid-js";

/** A signal kept on the phone under `key`, for what only the interface cares about. Where the phone keeps
 *  nothing it still holds for as long as the app runs. */
export function remembered<T>(key: string, first: T): [Accessor<T>, (value: T) => void] {
  let start = first;
  try {
    const stored = localStorage.getItem(key);
    if (stored !== null) start = JSON.parse(stored) as T;
  } catch (error) {
    console.warn(`remembered: cannot read ${key}:`, error);
  }
  const [value, set] = createSignal<T>(start);
  return [value, (next) => {
    set(() => next);
    try {
      localStorage.setItem(key, JSON.stringify(next));
    } catch (error) {
      console.warn(`remembered: cannot keep ${key}:`, error);
    }
  }];
}
