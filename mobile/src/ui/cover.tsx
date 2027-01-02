import { createEffect, createMemo, createSignal, on, Show } from "solid-js";
import { picture } from "../bridge";
import { Icon } from "./icon";

/** The pictures shown so far. One that comes back is there at once instead of fading in again. */
const seen = new Set<string>();

/** The pictures read ahead last. The page drops one that nothing refers to, and it would load again. */
let ahead = new Map<string, HTMLImageElement>();
/** Reads pictures that are about to be shown, so they are there at once. */
export function readAhead(addresses: string[]) {
  ahead = new Map(addresses.map((address) => {
    const known = ahead.get(address);
    if (known) return [address, known];
    const image = new Image();
    image.onload = () => seen.add(address);
    image.src = picture(address);
    return [address, image];
  }));
}

/** A cover that fades in once it has arrived. Without one it shows what kind of thing it stands for. */
export function Cover(props: {
  address: string | null | undefined; icon?: string; round?: boolean; eager?: boolean; class?: string;
}) {
  // The same picture named again loads nothing, so only a new address starts over.
  const address = createMemo(() => props.address);
  const first = () => (seen.has(address() ?? "") ? "shown" : "loading");
  const [state, setState] = createSignal<"loading" | "shown" | "missing">(first());
  createEffect(on(address, () => setState(first()), { defer: true }));
  return (
    <div class={`cover ${props.class ?? ""}`} classList={{ round: props.round }}>
      <Show when={!address() || state() === "missing"}>
        <Icon name={props.icon ?? "music"} size={22} class="stand-in" />
      </Show>
      <Show when={address() && state() !== "missing"}>
        <img
          src={picture(address()!)}
          alt=""
          loading={props.eager ? "eager" : "lazy"}
          decoding={seen.has(address()!) ? "sync" : "async"}
          classList={{ shown: state() === "shown" }}
          onLoad={() => { seen.add(address()!); setState("shown"); }}
          onError={() => setState("missing")}
        />
      </Show>
    </div>
  );
}
