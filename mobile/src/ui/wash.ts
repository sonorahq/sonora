// The blurred picture behind the player. It is blurred once, small, and stretched: a live CSS blur of
// that size is drawn anew with every change near it, which phones cannot keep up with.
import { picture } from "../bridge";

const SIDE = 64;

/** A tiny blurred copy of a picture, or nothing when that cannot be read. */
export function wash(address: string): Promise<HTMLCanvasElement | null> {
  return new Promise((resolve) => {
    const image = new Image();
    image.onerror = () => resolve(null);
    image.onload = () => {
      const canvas = document.createElement("canvas");
      canvas.width = canvas.height = SIDE;
      const context = canvas.getContext("2d")!;
      context.filter = "blur(7px) saturate(1.35)";
      // Drawn past its edges, which the blur would otherwise fade out.
      context.drawImage(image, -SIDE * 0.25, -SIDE * 0.25, SIDE * 1.5, SIDE * 1.5);
      resolve(canvas);
    };
    image.src = picture(address);
  });
}
