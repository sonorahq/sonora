/** How a scroll from TypeScript goes to its place, which is at once where motion is not wanted. */
export const smoothly = (): ScrollBehavior =>
  matchMedia("(prefers-reduced-motion: reduce)").matches ? "instant" : "smooth";
