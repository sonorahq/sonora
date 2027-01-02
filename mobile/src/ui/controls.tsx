import { For, Show, type JSX } from "solid-js";
import { t } from "../i18n";
import { smoothly } from "../motion";
import { trouble } from "../state/trouble";
import { Icon } from "./icon";

/** A button that is only an icon, which is announced by its name. */
export function IconButton(props: {
  icon: string; label: string; onClick: () => void; size?: number; on?: boolean; class?: string; disabled?: boolean;
}) {
  return (
    <button
      class={`icon-button press ${props.class ?? ""}`}
      classList={{ on: props.on }}
      aria-label={props.label}
      aria-pressed={props.on}
      disabled={props.disabled}
      onClick={(event) => {
        event.stopPropagation();
        props.onClick();
      }}
    >
      <Icon name={props.icon} size={props.size} />
    </button>
  );
}

export function Button(props: {
  label: string; onClick: () => void; icon?: string; kind?: "primary" | "danger"; disabled?: boolean; busy?: boolean;
}) {
  return (
    <button
      class={`button press ${props.kind ?? ""}`}
      disabled={props.disabled || props.busy}
      onClick={() => props.onClick()}
    >
      <Show when={props.busy} fallback={<Show when={props.icon}><Icon name={props.icon!} size={18} /></Show>}>
        <Spinner size={18} />
      </Show>
      {props.label}
    </button>
  );
}

export const Spinner = (props: { size?: number }) =>
  <Icon name="loader-circle" size={props.size ?? 24} class="spin" />;

/** What fills a page while it loads. */
export const Loading = () => <div class="middle" role="status" aria-busy="true"><Spinner /></div>;

/** What a page says when there is nothing on it. */
export const Empty = (props: { icon?: string; text: string; children?: JSX.Element }) => (
  <div class="middle">
    <Show when={props.icon}><Icon name={props.icon!} size={30} class="dim" /></Show>
    <p class="dim">{props.text}</p>
    {props.children}
  </div>
);

/** What a page says when it did not load. */
export function Trouble(props: { error: unknown; retry: () => void }) {
  return (
    <div class="middle">
      <Icon name={props.error === "Offline" ? "wifi-off" : "circle-alert"} size={30} class="dim" />
      <h2>{trouble(props.error).title}</h2>
      <p class="dim">{trouble(props.error).detail}</p>
      <Button label={t("trouble-retry")} onClick={props.retry} />
    </div>
  );
}

/** One of a few choices, side by side. They scroll when they outgrow the screen. */
export function Chips<T extends string>(props: {
  options: { id: T; label: string }[]; chosen: T; onChoose: (id: T) => void;
}) {
  return (
    <div class="chips" role="tablist">
      <For each={props.options}>
        {(option) => (
          <button
            class="chip press"
            role="tab"
            aria-selected={props.chosen === option.id}
            onClick={(event) => {
              event.currentTarget.scrollIntoView({ inline: "center", block: "nearest", behavior: smoothly() });
              props.onChoose(option.id);
            }}
          >
            {option.label}
          </button>
        )}
      </For>
    </div>
  );
}

/** The row over a list: a field that searches it, and beside it what else the list offers. */
export const ListTools = (props: { value: string; placeholder: string; onInput: (value: string) => void; children?: JSX.Element }) => (
  <div class="list-head">
    <SearchField value={props.value} placeholder={props.placeholder} onInput={props.onInput} />
    {props.children}
  </div>
);

export function SearchField(props: {
  value: string; placeholder: string; onInput: (value: string) => void; onSubmit?: () => void;
}) {
  return (
    <label class="field search-field">
      <Icon name="search" size={17} class="dim" />
      <input
        type="search"
        enterkeyhint="search"
        autocapitalize="off"
        autocomplete="off"
        spellcheck={false}
        placeholder={props.placeholder}
        aria-label={props.placeholder}
        value={props.value}
        onInput={(event) => props.onInput(event.currentTarget.value)}
        onKeyDown={(event) => {
          if (event.key !== "Enter") return;
          event.currentTarget.blur();
          props.onSubmit?.();
        }}
      />
      <Show when={props.value}>
        <IconButton icon="x" size={16} class="arrives" label={t("common-clear")} onClick={() => props.onInput("")} />
      </Show>
    </label>
  );
}
