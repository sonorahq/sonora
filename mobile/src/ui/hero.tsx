import { Show, type JSX } from "solid-js";
import { isDark } from "../theme";
import { coverColor, css, toned } from "./color";
import { Cover } from "./cover";
import { Dither } from "./melt";

/** The head of an album, a playlist or a song: its cover over a wash of the cover's own colour. */
export function Hero(props: {
  cover: string | null | undefined; icon: string; title: string; lines: JSX.Element; actions?: JSX.Element; round?: boolean;
}) {
  const color = coverColor(() => props.cover);
  const wash = () => color.latest ? css(isDark() ? toned(color.latest, 0.2, 0.36) : toned(color.latest, 0.7, 0.86)) : "var(--secondary)";
  return (
    <div class="hero">
      <div class="hero-wash" style={{ "background-color": wash() }} aria-hidden="true"><Dither height={Math.round(innerWidth * 1.02)} /></div>
      <Cover address={props.cover} icon={props.icon} round={props.round} eager class="hero-cover" />
      <h1>{props.title}</h1>
      <div class="hero-lines dim">{props.lines}</div>
      <Show when={props.actions}>{props.actions}</Show>
    </div>
  );
}
