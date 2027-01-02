// The desktop's themes. The two of its own repeat `Theme::dark` and `Theme::light` of
// crates/ui/src/theme.rs, the others are the files in assets/themes.
import { createEffect, createMemo, createResource, createSignal, on, onCleanup, type Accessor } from "solid-js";
import { phone } from "./bridge";
import { neighbours, track } from "./state/player";
import { remembered } from "./state/remembered";
import { playerOpen, stacks, tab } from "./state/router";
import { channels, hueOf, overCover, tinted, type Hue, type Palette } from "./tint";

export interface Theme { id: string; name: string; colors: Palette }

const DARK: Palette = {
  background: "#0b0b0b", foreground: "#fafafa", border: "#50505066", muted: "#262626",
  overlay: "#0000008c", muted_foreground: "#919191", secondary: "#171717",
  primary: "#fafafa", primary_foreground: "#171717", danger: "#7f1d1d", danger_foreground: "#fef2f2",
  popover: "#141414", popover_foreground: "#fafafa", progress_bar: "#f5f5f5", sidebar: "#070707",
  sidebar_border: "#181818", table_active: "#1e40af33", status_error: "#ff6369",
  status_success: "#4ade80",
};
const LIGHT: Palette = {
  background: "#fafafa", foreground: "#171717", border: "#9b9b9b66", muted: "#e5e5e5",
  overlay: "#0000008c", muted_foreground: "#5e5e5e", secondary: "#f5f5f5",
  primary: "#171717", primary_foreground: "#fafafa", danger: "#b91c1c", danger_foreground: "#fef2f2",
  popover: "#ffffff", popover_foreground: "#171717", progress_bar: "#262626", sidebar: "#ededed",
  sidebar_border: "#e4e4e4", table_active: "#2563eb1f", status_error: "#dc2626",
  status_success: "#16a34a",
};
const files = import.meta.glob<{ name: string; theme: Palette }>("../../assets/themes/**/*.json", {
  eager: true, import: "default",
});

export const THEMES: Theme[] = Object.entries(files)
  .map(([path, { name, theme }]) => ({
    id: path.split("/themes/")[1].replace(".json", ""), name, colors: theme,
  }))
  .sort((a, b) => a.name.localeCompare(b.name));

/** What marks a download, unless a theme names a `status_info` of its own. */
const DOWNLOAD = { dark: "#0a84ff", light: "#0071f2" };

/** The corners the desktop offers, as `Rounding` of crates/ui/src/metrics.rs rounds them. */
export const CORNERS = { square: 0, subtle: 6, rounded: 10, round: 20 } as const;
export type Corners = keyof typeof CORNERS;

export const [themeId, setThemeId] = remembered("theme", "system");
/** Whether the app wears the colours of the cover that plays. Only the neutral themes take them, so
 *  choosing any other turns it off, as on the desktop. */
export const [adaptive, setAdaptive] = remembered("adaptive", false);
export function chooseTheme(id: string) {
  setThemeId(id);
  if (THEMES.some((theme) => theme.id === id)) setAdaptive(false);
}
export function adapt(on: boolean) {
  setAdaptive(on);
  if (on && THEMES.some((theme) => theme.id === themeId())) setThemeId("system");
}
export const [corners, setCorners] = remembered<Corners>("corners", "subtle");

const night = matchMedia("(prefers-color-scheme: dark)");
const [dark, setDark] = createSignal(night.matches);
night.addEventListener("change", (event) => setDark(event.matches));

const luma = (hex: string) => {
  const [r, g, b] = channels(hex);
  return r * 0.2126 + g * 0.7152 + b * 0.0722;
};
const light = (hex: string) => luma(hex) > 128;
/** Whether a fill is so bright that what stands on it has to be dark. */
const bright = (hex: string) => luma(hex) > 150;

const plain = createMemo<Palette>(() => {
  const chosen = THEMES.find((theme) => theme.id === themeId())?.colors;
  const id = themeId() === "system" ? (dark() ? "dark" : "light") : themeId();
  const colors = !chosen ? (id === "light" ? LIGHT : DARK) : { ...(light(chosen.background) ? LIGHT : DARK), ...chosen };
  const download = chosen?.status_info ?? DOWNLOAD[light(colors.background) ? "light" : "dark"];
  return { ...colors, download, download_foreground: bright(download) ? "#0b0b0b" : "#ffffff" };
});

/** The hue of the cover that plays. The last one stays until the next is read. */
const [playing] = createResource(() => track()?.cover || undefined, (cover) => hueOf([cover]));
/** The pages that bring colours of their own, by the key of their place in the stack. */
const [brought, setBrought] = createSignal<ReadonlyMap<number, Accessor<Hue | null | undefined>>>(new Map());
/** Gives the whole app the colour of `pictures` taken together for as long as the page that calls this
 *  is the one on screen. Until there are any, it keeps what it wears. */
export function wearPictures(pictures: Accessor<string[] | undefined>) {
  const key = stacks[tab()].at(-1)!.key;
  const [hue] = createResource(() => (adaptive() && pictures()) || undefined, hueOf);
  setBrought((before) => new Map(before).set(key, () => (hue.state === "unresolved" ? undefined : hue.latest)));
  onCleanup(() => setBrought((before) => new Map([...before].filter(([one]) => one !== key))));
}
const tint = createMemo<Hue | null>((before) => {
  if (!adaptive()) return null;
  // The player lies over the page and belongs to the song.
  const page = playerOpen() ? undefined : brought().get(stacks[tab()].at(-1)!.key);
  if (!page) return track()?.cover ? playing.latest ?? null : null;
  const hue = page();
  return hue === undefined ? before : hue;
}, null);

/** The colours the app wears. */
export const palette = createMemo<Palette>(() => {
  const hue = tint();
  if (!hue) return plain();
  const colors = tinted(plain(), hue);
  return { ...colors, download: colors.primary, download_foreground: colors.primary_foreground };
});

/** The colours of the player, which are those of its song whatever the app wears. `cover` is the
 *  average colour behind it. */
export const songColors = (cover: [number, number, number] | null | undefined) => {
  const hue = track()?.cover ? playing.latest : null;
  return overCover(hue ? tinted(plain(), hue) : plain(), cover);
};

/** What follows from the text where a palette does not name it, as theme.css has it. */
const CONTROLS = {
  control: "color-mix(in srgb, var(--foreground) 9%, transparent)",
  control_active: "color-mix(in srgb, var(--foreground) 20%, transparent)",
};
/** A palette as the custom properties of an element. */
export const worn = (colors: Palette) =>
  Object.fromEntries(Object.entries({ ...CONTROLS, ...colors }).map(([name, color]) => [`--${name.replaceAll("_", "-")}`, color]));

/** Whether the page is dark, which decides how covers are washed into it. */
export const isDark = createMemo(() => !light(palette().background));

/** Keeps the page's custom properties on the chosen theme. */
export function wearTheme() {
  createEffect(() => {
    const style = document.documentElement.style;
    for (const [name, color] of Object.entries(worn(palette()))) style.setProperty(name, color);
    style.setProperty("--radius", `${CORNERS[corners()]}px`);
    style.colorScheme = isDark() ? "dark" : "light";
  });
  createEffect(() => void phone.bars(isDark() ? "dark" : "light"));
  // The next cover is read ahead, so the colours change together with the song.
  createEffect(on(() => neighbours().after?.cover, (cover) => void (cover && hueOf([cover]))));
}
