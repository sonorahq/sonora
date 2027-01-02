// The colours of a cover, read from a tiny copy of it.
import { createResource, type Accessor } from "solid-js";
import { picture } from "../bridge";

export type Color = [number, number, number];
const SIDE = 20;
const found = new Map<string, Promise<Color | null>>();

/** The average colour of a picture. Vivid pixels count for more, so a small bright motif on black
 *  still tells what the cover looks like. */
export function average(address: string): Promise<Color | null> {
  const known = found.get(address);
  if (known) return known;
  const reading = new Promise<Color | null>((resolve) => {
    const image = new Image();
    image.crossOrigin = "anonymous";
    image.onerror = () => resolve(null);
    image.onload = () => {
      const canvas = document.createElement("canvas");
      canvas.width = canvas.height = SIDE;
      const context = canvas.getContext("2d", { willReadFrequently: true })!;
      context.drawImage(image, 0, 0, SIDE, SIDE);
      const { data } = context.getImageData(0, 0, SIDE, SIDE);
      const sum = [0, 0, 0, 0];
      for (let at = 0; at < data.length; at += 4) {
        const [r, g, b] = [data[at], data[at + 1], data[at + 2]];
        const weight = 0.15 + (Math.max(r, g, b) - Math.min(r, g, b)) / 255;
        sum[0] += r * weight;
        sum[1] += g * weight;
        sum[2] += b * weight;
        sum[3] += weight;
      }
      resolve([sum[0] / sum[3], sum[1] / sum[3], sum[2] / sum[3]]);
    };
    image.src = picture(address);
  });
  found.set(address, reading);
  // One that failed is asked for again, as a network may be back by then.
  void reading.then((color) => color ?? found.delete(address));
  return reading;
}

/** One colour out of several pictures, such as the latest covers of an artist. */
export async function blended(addresses: string[]): Promise<Color | null> {
  const colors = (await Promise.all(addresses.map(average))).filter((color) => color !== null);
  if (!colors.length) return null;
  return [0, 1, 2].map((at) => colors.reduce((sum, color) => sum + color[at], 0) / colors.length) as Color;
}

/** The same hue at a lightness text and the page can live with. */
export function toned([r, g, b]: Color, low: number, high: number): Color {
  const light = (Math.max(r, g, b) + Math.min(r, g, b)) / 510;
  const wanted = Math.min(Math.max(light, low), high);
  if (light < 0.01) return [wanted * 255, wanted * 255, wanted * 255];
  if (wanted <= light) return [r, g, b].map((c) => (c * wanted) / light) as Color;
  const lift = (wanted - light) / (1 - light);
  return [r, g, b].map((c) => c + (255 - c) * lift) as Color;
}

export const css = ([r, g, b]: Color, alpha = 1) =>
  `rgb(${Math.round(r)} ${Math.round(g)} ${Math.round(b)} / ${alpha})`;

/** The average colour of whatever cover `address` names at the moment. */
export function coverColor(address: Accessor<string | null | undefined>) {
  const [color] = createResource(() => address() || undefined, average);
  return color;
}
