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

export async function readAccounts() {
  setList(await core.accounts());
  setKnown(true);
}

export const choose = (slug: string) => setChosen(slug);

/** What the account on show can do, so a menu offers nothing it has no answer for. */
export const [abilities] = createResource(
  () => account() && [account()!.slug, account()!.away] as const,
  ([slug]) => core.abilities(slug),
);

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
    if (!slug) return;
    void core.showAccount(slug);
    void core.openLibrary(slug, false).catch(() => {});
  }));
}
