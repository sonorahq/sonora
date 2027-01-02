// The desktop's own translations, read from assets/i18n. Call `t` while rendering, never ahead of
// time, so a change of language redraws the page.
import { FluentBundle, FluentResource, type FluentVariable } from "@fluent/bundle";
import { createSignal } from "solid-js";
import { remembered } from "./state/remembered";

const BASE = "en-US";
const english = import.meta.glob<string>("../../assets/i18n/en-US/*.ftl", {
  eager: true, query: "?raw", import: "default",
});
const others = import.meta.glob<string>(["../../assets/i18n/*/*.ftl", "!**/en-US/*"], {
  query: "?raw", import: "default",
});

function bundle(locale: string, texts: string[]) {
  const bundle = new FluentBundle(locale, { useIsolating: false });
  for (const text of texts) bundle.addResource(new FluentResource(text));
  return bundle;
}

const locale = (path: string) => path.split("/").at(-2)!;
const fallback = bundle(BASE, Object.values(english));
const [active, setActive] = createSignal(fallback);

export const LANGUAGES = [BASE, ...new Set(Object.keys(others).map(locale))].sort();
/** The language the listener chose, or nothing for the phone's own. */
export const [language, keepLanguage] = remembered<string | null>("language", null);

/** The shipped language nearest to what the phone asks for. */
function nearest(asked: readonly string[]): string {
  for (const tag of asked) {
    const wanted = new Intl.Locale(tag).maximize();
    const same = LANGUAGES.filter((id) => new Intl.Locale(id).language === wanted.language);
    const exact = same.find((id) => id === tag)
      ?? same.find((id) => new Intl.Locale(id).maximize().region === wanted.region)
      ?? same.find((id) => new Intl.Locale(id).maximize().script === wanted.script);
    if (exact ?? same[0]) return exact ?? same[0];
  }
  return BASE;
}

let spoken = 0;
export async function speak(chosen: string | null): Promise<void> {
  const mine = ++spoken;
  keepLanguage(chosen);
  const id = chosen ?? nearest(navigator.languages);
  const files = Object.entries(others).filter(([path]) => locale(path) === id);
  const texts = await Promise.all(files.map(([, load]) => load()));
  // Another language was chosen while this one was read.
  if (mine !== spoken) return;
  const loaded = id === BASE ? fallback : bundle(id, texts);
  document.documentElement.lang = id;
  document.documentElement.dir = id === "fa" ? "rtl" : "ltr";
  setActive(loaded);
}

/** The text of `key`, from English where the language lacks it. */
export function t(key: string, args?: Record<string, FluentVariable>): string {
  for (const bundle of [active(), fallback]) {
    const pattern = bundle.getMessage(key)?.value;
    if (pattern) return bundle.formatPattern(pattern, args).trim();
  }
  if (import.meta.env.DEV) console.warn(`i18n: no text for ${key}`);
  return key;
}

/** A title a service gave: its own words, or the key of one of ours where it has none to give. */
export const titled = (title: string) => (fallback.hasMessage(title) ? t(title) : title);

/** A number as the language writes it. */
export const number = (value: number) => value.toLocaleString(document.documentElement.lang);

/** A language by the name it calls itself. */
export function languageName(id: string): string {
  const name = new Intl.DisplayNames([id], { type: "language" }).of(id) ?? id;
  return name.charAt(0).toLocaleUpperCase(id) + name.slice(1);
}
