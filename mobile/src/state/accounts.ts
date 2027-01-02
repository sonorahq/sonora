import { createEffect, createMemo, createResource, createSignal, on } from "solid-js";
import { hear } from "../bridge";
import { core, type Account } from "../core";
import { remembered } from "./remembered";

const [list, setList] = createSignal<Account[]>([]);
/** Whether the accounts were read at all, so a launch does not flash the welcome page. */
export const [known, setKnown] = createSignal(false);
const [chosen, setChosen] = remembered<string | null>("account", null);

export const accounts = list;
/** The account the pages show. */
export const account = createMemo<Account | undefined>(
  () => list().find((one) => one.slug === chosen()) ?? list()[0],
);
export const slug = createMemo(() => account()?.slug ?? "");

let reads = 0;
export async function readAccounts() {
  const mine = ++reads;
  const found = await core.accounts();
  // A later read knows more, and may have answered first.
  if (mine !== reads) return;
  setList(found);
  setKnown(true);
}

export const choose = (slug: string) => setChosen(slug);

/** What the account on show can do, so a menu offers nothing it has no answer for. */
export const [abilities] = createResource(
  () => account() && [account()!.slug, account()!.away] as const,
  ([slug]) => core.abilities(slug),
);
/** What the account `provider` can do, which need not be the one on show. */
export function abilitiesOf(provider: string) {
  const [own] = createResource(() => (provider === slug() ? undefined : provider), (provider) => core.abilities(provider));
  return () => (provider === slug() ? abilities() : own());
}
/** The account the core was told is on show, which its preferences are about. */
export const [shown, setShown] = createSignal("");

/** The core is told of one account after the other, or an earlier one could reach it last. */
let telling: Promise<unknown> = Promise.resolve();

export function followAccounts() {
  void readAccounts();
  hear((event) => {
    if (event.kind === "accounts" || event.kind === "lapsed") void readAccounts();
    if (event.kind === "sessionFollows") choose(event.value);
  });
  document.addEventListener("visibilitychange", () => {
    if (!document.hidden) void core.checkAccounts();
  });
  createEffect(on(slug, (slug) => {
    if (!slug) return void setShown("");
    const current = () => slug === account()?.slug;
    telling = telling.then(async () => {
      if (!current()) return;
      await core.showAccount(slug).catch(() => {});
      if (current()) setShown(slug);
    });
    void core.openLibrary(slug, false).catch(() => {});
  }));
}
