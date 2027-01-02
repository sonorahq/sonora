import { Show, type JSX } from "solid-js";
import { t } from "../i18n";
import { Icon } from "./icon";

/** The row under a page's title: play and shuffle, with what else the page offers beside them. */
export const PlayActions = (props: { onPlay: () => void; onShuffle: () => void; children?: JSX.Element; disabled?: boolean }) => (
  <div class="actions">
    <button class="button primary press" disabled={props.disabled} onClick={props.onPlay}><Icon name="play-filled" size={17} />{t("common-play")}</button>
    <button class="button press" disabled={props.disabled} onClick={props.onShuffle}><Icon name="shuffle" size={17} />{t("player-shuffle")}</button>
    <Show when={props.children}><div class="actions-end">{props.children}</div></Show>
  </div>
);
