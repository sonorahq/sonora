import { createMemo } from "solid-js";
import { remembered } from "../state/remembered";

const files = import.meta.glob<string>("../../../assets/icons/*/*.svg", {
  eager: true, query: "?raw", import: "default",
});
/** The packs of assets/icons, and the one the others fall back to. */
export const PACKS = ["lucide", "remix", "solar", "iconoir"] as const;
export const [pack, setPack] = remembered<(typeof PACKS)[number]>("icons", "lucide");

/** Reads an icon. One that names only its size would be cut off when it is drawn smaller, so that
 *  size becomes its view box. */
const find = (folder: string, name: string) => {
  const svg = files[`../../../assets/icons/${folder}/${name}.svg`];
  if (!svg || /viewBox/i.test(svg)) return svg;
  return svg.replace(/<svg([^>]*?)\swidth="(\d+)"\s+height="(\d+)"/, '<svg$1 viewBox="0 0 $2 $3"');
};

/** An icon of the chosen pack by its file name, as the desktop's `icons::path` finds it. */
export function Icon(props: { name: string; size?: number; class?: string }) {
  const svg = createMemo(() => find(pack(), props.name) ?? find("common", props.name) ?? find("lucide", props.name) ?? "");
  return (
    <span
      class={`icon ${props.class ?? ""}`}
      style={{ "--size": `${props.size ?? 22}px` }}
      aria-hidden="true"
      innerHTML={svg()}
    />
  );
}

/** A service's own mark, or a note for one that has none. */
export function ServiceIcon(props: { kind: string; size?: number }) {
  const name = () => ({ youtube: "youtubemusic", apple: "applemusic" })[props.kind] ?? props.kind;
  return <Icon name={find("common", name()) ? name() : "music"} size={props.size} class="filled" />;
}
