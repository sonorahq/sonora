// The adaptive theme: a palette washed in the hue of a cover. `hueOf` follows crates/ui/src/palette.rs
// and `tinted` follows `Theme::tinted` of crates/ui/src/theme.rs, with the same figures.
import { picture } from "./bridge";

export type Palette = Record<string, string>;
/** A colour by hue, saturation and lightness, each from 0 to 1. */
export interface Hue { h: number; s: number; l: number }

/** A picture is read at this size, which comes to the desktop's 6000 pixels. */
const SIDE = 77;
const BINS = 24;
const MIN_ALPHA = 128;
const MIN_SATURATION = 0.14;
const [MIN_LIGHTNESS, MAX_LIGHTNESS] = [0.1, 0.94];
/** How much of a picture a hue has to fill to count as its own. */
const MIN_SHARE = 0.01;
/** What it has to weigh as well, so a lone splash on an empty picture names none. */
const MIN_WEIGHT = 25;
/** How many answers are kept. */
const KEPT = 200;
const found = new Map<string, Promise<Hue | null>>();

/** The hue that leads in some pictures taken together, or nothing for those without colour. */
export function hueOf(addresses: string[]): Promise<Hue | null> {
  const key = addresses.join("\n");
  const known = found.get(key);
  if (known) return known;
  const reading = Promise.all(addresses.map(pixels)).then((all) => {
    const read = all.filter((one) => one !== null);
    if (!read.length) found.delete(key);
    return lead(read);
  });
  if (found.size >= KEPT) found.delete(found.keys().next().value!);
  found.set(key, reading);
  return reading;
}

function pixels(address: string): Promise<Uint8ClampedArray | null> {
  return new Promise((resolve) => {
    const image = new Image();
    image.crossOrigin = "anonymous";
    image.onerror = () => resolve(null);
    image.onload = () => {
      const canvas = document.createElement("canvas");
      canvas.width = canvas.height = SIDE;
      const context = canvas.getContext("2d", { willReadFrequently: true })!;
      context.drawImage(image, 0, 0, SIDE, SIDE);
      resolve(context.getImageData(0, 0, SIDE, SIDE).data);
    };
    image.src = picture(address);
  });
}

/** Sorts the coloured pixels by hue and answers with the mean of the fullest part of the circle. */
function lead(pictures: Uint8ClampedArray[]): Hue | null {
  const bins = Array.from({ length: BINS }, () => ({ weight: 0, x: 0, y: 0, s: 0, l: 0 }));
  let sampled = 0;
  for (const data of pictures) {
    for (let at = 0; at < data.length; at += 4) {
      if (data[at + 3] < MIN_ALPHA) continue;
      sampled++;
      const { h, s, l } = toHue(data[at], data[at + 1], data[at + 2]);
      if (s < MIN_SATURATION || l < MIN_LIGHTNESS || l > MAX_LIGHTNESS) continue;
      const bin = bins[Math.min(BINS - 1, Math.floor(h * BINS))];
      // On a dark cover the little light colour is the accent, not the black around it.
      const weight = s * (0.3 + 0.7 * l);
      bin.weight += weight;
      bin.x += Math.cos(h * 2 * Math.PI) * weight;
      bin.y += Math.sin(h * 2 * Math.PI) * weight;
      bin.s += s * weight;
      bin.l += l * weight;
    }
  }
  const beside = (at: number) => [bins[at], bins[(at + BINS - 1) % BINS], bins[(at + 1) % BINS]];
  const score = (at: number) => { const [own, ...next] = beside(at); return own.weight + (next[0].weight + next[1].weight) * 0.5; };
  const peak = bins.reduce((best, _, at) => (score(at) > score(best) ? at : best), 0);
  if (score(peak) < Math.max(sampled * MIN_SHARE, MIN_WEIGHT)) return null;
  const sum = (of: "weight" | "x" | "y" | "s" | "l") => beside(peak).reduce((sum, bin) => sum + bin[of], 0);
  const angle = Math.atan2(sum("y"), sum("x")) / (2 * Math.PI);
  return { h: (angle + 1) % 1, s: sum("s") / sum("weight"), l: sum("l") / sum("weight") };
}

const SURFACE = 0.5;
const BORDER = 0.4;
const TEXT = 0.12;
const MAX_WASH = 0.7;
const ACCENT = [0.6, 0.85];
const CONTROL = { dark: 0.72, light: 0.3 };
/** The contrast secondary text keeps, and the steps it is moved by to get there. */
const READABLE = 4.5;
/** The contrast the label of a button keeps. */
const LEGIBLE = 3;
const LIFT = 0.005;

/** `colors` washed in `tint`, its controls and its progress in the hue itself. Every surface keeps its
 *  lightness, so what was readable stays so. */
export function tinted(colors: Palette, tint: Hue): Palette {
  const at = (name: string) => { const [r, g, b, a] = channels(colors[name]); return { ...toHue(r, g, b), a }; };
  const dark = at("background").l < 0.5;
  const out: Palette = { ...colors };
  const wash = (strength: number, ...names: string[]) => names.forEach((name) => {
    const base = at(name);
    out[name] = toHex({ h: tint.h, s: Math.min(base.s + tint.s * strength, MAX_WASH), l: base.l }, base.a);
  });
  wash(SURFACE, "background", "secondary", "muted", "popover", "sidebar");
  wash(BORDER, "border", "sidebar_border");
  wash(TEXT, "foreground", "popover_foreground", "muted_foreground");
  const control = { h: tint.h, s: Math.min(tint.s, MAX_WASH), l: dark ? CONTROL.dark : CONTROL.light };
  out.control = toHex(control, dark ? 0.13 : 0.11);
  out.control_active = toHex(control, dark ? 0.27 : 0.22);

  const accent = (l: number, a = 1) => toHex({ h: tint.h, s: Math.min(ACCENT[1], Math.max(ACCENT[0], tint.s)), l }, a);
  out.primary = out.progress_bar = accent(dark ? 0.72 : 0.42);
  out.primary_foreground = labelOn(out.primary, dark);
  out.table_active = accent(dark ? 0.44 : 0.5, 0.22);

  const muted = { ...toHue(...rgb(out.muted_foreground)) };
  const grounds = ["background", "popover", "sidebar", "secondary", "muted"].map((name) => rgb(out[name]));
  const fills = grounds.slice(0, 3).flatMap((ground) => [out.table_active, out.control].map((fill) => over(channels(fill), ground)));
  const reads = () => [...grounds, ...fills].every((ground) => contrast(rgb(toHex(muted)), ground) >= READABLE);
  while (muted.l > LIFT && muted.l < 1 - LIFT && !reads()) muted.l += dark ? LIFT : -LIFT;
  out.muted_foreground = toHex(muted);
  return out;
}

/** What is written on a control filled with `fill`. It is light on a light page, unless the hue is one
 *  that stays bright, as yellow does. */
function labelOn(fill: string, dark: boolean): string {
  const { h, s } = toHue(...rgb(fill));
  const label = (l: number) => toHex({ h, s: Math.min(s, 0.25), l });
  return dark || contrast(rgb(label(0.98)), rgb(fill)) < LEGIBLE ? label(0.08) : label(0.98);
}

/** How much of a cover shows through behind the player, at its controls and at its top, each with the
 *  contrast that what is drawn there keeps. */
const BEHIND = [[0.3, READABLE], [0.58, LEGIBLE]] as const;
/** How much of the cover is taken away at a time where no accent reads on it. */
const FADE = 0.05;
/** `colors` for what is drawn over the wash of a cover of the average colour `cover`. The accent is
 *  moved away from it just far enough to be read. Where no lightness does, `behind` says how much of
 *  the wash may stay. */
export function overCover(colors: Palette, cover: Rgb | null | undefined): { colors: Palette; behind: number } {
  const ground = rgb(colors.background);
  const dark = toHue(...ground).l < 0.5;
  const ink = toHue(...rgb(colors.primary));
  let behind = 1;
  const reads = () => BEHIND.every(([share, wanted]) =>
    contrast(rgb(toHex(ink)), over([...(cover ?? ground), share * behind], ground)) >= wanted);
  while (ink.l > LIFT && ink.l < 1 - LIFT && !reads()) ink.l += dark ? LIFT : -LIFT;
  while (behind > 0 && !reads()) behind = Math.max(0, behind - FADE);
  const primary = toHex(ink);
  return { colors: { ...colors, primary, progress_bar: primary, primary_foreground: labelOn(primary, dark) }, behind };
}

type Rgb = [number, number, number];
/** The red, green and blue of a `#rrggbb` colour, and its alpha from 0 to 1. */
export function channels(hex: string): [number, number, number, number] {
  const at = (from: number) => parseInt(hex.slice(from, from + 2), 16);
  return [at(1), at(3), at(5), hex.length > 7 ? at(7) / 255 : 1];
}
const rgb = (hex: string) => channels(hex).slice(0, 3) as Rgb;
const over = ([r, g, b, a]: [number, number, number, number], ground: Rgb) =>
  [r, g, b].map((c, at) => c * a + ground[at] * (1 - a)) as Rgb;

function toHue(r: number, g: number, b: number): Hue {
  const [high, low] = [Math.max(r, g, b) / 255, Math.min(r, g, b) / 255];
  const [l, range] = [(high + low) / 2, high - low];
  if (!range) return { h: 0, s: 0, l };
  const turn = high * 255 === r ? (g - b) / 255 / range : high * 255 === g ? 2 + (b - r) / 255 / range : 4 + (r - g) / 255 / range;
  return { h: ((turn / 6) + 1) % 1, s: range / (1 - Math.abs(2 * l - 1)), l };
}
function toHex({ h, s, l }: Hue, alpha = 1): string {
  const part = (n: number) => {
    const k = (n + h * 12) % 12;
    return l - s * Math.min(l, 1 - l) * Math.max(-1, Math.min(k - 3, 9 - k, 1));
  };
  const hex = (value: number) => Math.round(Math.min(1, Math.max(0, value)) * 255).toString(16).padStart(2, "0");
  return `#${hex(part(0))}${hex(part(8))}${hex(part(4))}${alpha < 1 ? hex(alpha) : ""}`;
}

const luminance = (color: Rgb) => {
  const [r, g, b] = color.map((c) => (c / 255 <= 0.04045 ? c / 255 / 12.92 : ((c / 255 + 0.055) / 1.055) ** 2.4));
  return 0.2126 * r + 0.7152 * g + 0.0722 * b;
};
/** The contrast of two colours as the WCAG counts it, from 1 to 21. */
export function contrast(one: Rgb, other: Rgb): number {
  const [a, b] = [luminance(one), luminance(other)];
  return (Math.max(a, b) + 0.05) / (Math.min(a, b) + 0.05);
}
