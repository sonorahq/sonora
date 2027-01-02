// The foot of a banner, where a picture turns into the page. The picture blurs step by step on its
// way down while the page's colour comes in over it, dithered, so no band and no edge ever shows.
import { createMemo, For, type JSX } from "solid-js";
import { picture } from "../bridge";
import type { Color } from "./color";

/** The blurs the picture steps through, each with where it starts and where it has taken over, as
 *  shares of the banner's height. They follow `BLURS` of the desktop's banner. */
const BLURS = [[2, 0.46, 0.6], [6, 0.56, 0.72], [14, 0.66, 0.84], [30, 0.78, 0.96]];
/** How wide the dithered strip is before it repeats, in pixels of the screen. */
const TILE = 256;
const drawn = new Map<number, string>();

/** Noise that spreads evenly and repeats nowhere an eye would notice. */
const noise = (x: number, y: number) => {
  const inner = 0.06711056 * x + 0.00583715 * y;
  const outer = 52.9829189 * (inner - Math.floor(inner));
  return outer - Math.floor(outer);
};

/** A mask that turns from clear to full on its way down, `height` tall. Every pixel is rounded up or
 *  down by the noise, and near the middle the grain is strong enough to read as texture. */
function dithered(height: number): string {
  const scale = Math.min(3, devicePixelRatio || 1);
  const rows = Math.round(height * scale);
  const known = drawn.get(rows);
  if (known) return known;
  const canvas = document.createElement("canvas");
  canvas.width = TILE;
  canvas.height = rows;
  const context = canvas.getContext("2d")!;
  const image = context.createImageData(TILE, rows);
  for (let y = 0; y < rows; y++) {
    const way = y / (rows - 1);
    const cover = way * way * (3 - 2 * way);
    const grain = 0.2 * Math.sin(Math.PI * way);
    for (let x = 0; x < TILE; x++) {
      const at = (y * TILE + x) * 4;
      const alpha = cover + (noise(x, y) - 0.5) * grain;
      image.data[at + 3] = Math.round(Math.min(1, Math.max(0, alpha)) * 255);
    }
  }
  context.putImageData(image, 0, 0);
  const url = canvas.toDataURL();
  drawn.set(rows, url);
  return url;
}

/** The dithered turn into the page's colour, over the lower `height` pixels of what holds it. */
export function Dither(props: { height: number }) {
  const strip = createMemo(() => dithered(props.height));
  const scale = Math.min(3, devicePixelRatio || 1);
  return <i class="dither" style={{ height: `${props.height}px`, "mask-image": `url(${strip()})`, "mask-size": `${TILE / scale}px 100%` }} />;
}

/** A portrait that fills the top of a page and melts into it. What stands on it comes as children.
 *  `onMissing` hears that there is no picture at the address after all. */
export function Portrait(props: { address: string; onMissing: () => void; children: JSX.Element }) {
  const source = () => picture(props.address);
  return (
    <div class="portrait">
      <div class="portrait-picture" aria-hidden="true">
        <img src={source()} alt="" class="sharp" onError={() => props.onMissing()} />
        <For each={BLURS}>
          {([blur, from, to]) => (
            <img src={source()} alt="" style={{
              filter: `blur(${blur}px)`,
              "mask-image": `linear-gradient(to bottom, transparent ${from * 100}%, #000 ${to * 100}%)`,
            }} />
          )}
        </For>
        <Dither height={Math.round(innerWidth * 0.72)} />
      </div>
      <div class="portrait-words">{props.children}</div>
    </div>
  );
}

/** What stands in for a portrait: one colour that fades into the page. */
export function Glow(props: { color: Color | null | undefined; children: JSX.Element }) {
  return (
    <div class="glow">
      <div class="glow-color" style={{ "background-color": props.color ? `rgb(${props.color.map(Math.round).join(" ")})` : "var(--secondary)" }} aria-hidden="true">
        <Dither height={Math.round(innerWidth * 0.86)} />
      </div>
      <div class="portrait-words">{props.children}</div>
    </div>
  );
}
