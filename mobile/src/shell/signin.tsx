// Signing in to a service. Most open their own page inside the app, and what they ask on the way comes
// back as prompts.
import { createEffect, createResource, createSignal, For, Match, onCleanup, Show, Switch } from "solid-js";
import { phone } from "../bridge";
import { core, type Service, type SignInPrompt, type SignInRequest } from "../core";
import { t } from "../i18n";
import { accounts, choose, readAccounts } from "../state/accounts";
import { needsNotice } from "../state/saves";
import { signInTrouble } from "../state/trouble";
import { Button, Loading } from "../ui/controls";
import { Icon, ServiceIcon } from "../ui/icon";
import { raise, SheetRow } from "../ui/sheet";
import { savingNotice } from "./saving";

/** Every service there is, each with whether it is signed in to. */
export function ServiceRows() {
  const [services] = createResource(() => core.services());
  const signedIn = (service: Service) => accounts().filter((one) => one.kind === service.kind);
  return (
    <Show when={services()} fallback={<Loading />}>
      <div class="group">
        <For each={services()}>
          {(service) => (
            <button class="setting press-row" onClick={() => signIn(service)}>
              <span class="service"><ServiceIcon kind={service.kind} size={24} /></span>
              <span class="grow"><span class="block">{service.name}</span>
                <Show when={signedIn(service).length}><span class="dim small">{t("settings-provider-signed-in")}</span></Show></span>
              <Icon name="chevron-right" size={18} class="dim" />
            </button>
          )}
        </For>
      </div>
    </Show>
  );
}

const WAYS: Record<string, string> = { account: "login-account", profile: "login-profile", server: "login-server-pick", library: "login-library" };

/** Opens the sheet that signs in to `service`. */
export function signIn(service: Service) {
  raise((sheet) => {
    const form = service.methods.includes("Credentials");
    const [prompt, setPrompt] = createSignal<SignInPrompt | null>(null);
    const [busy, setBusy] = createSignal(false);
    const [problem, setProblem] = createSignal<string | null>(null);
    const [server, setServer] = createSignal("");
    const [name, setName] = createSignal("");
    const [password, setPassword] = createSignal("");

    const answer = async (asked: SignInPrompt) => {
      setPrompt(asked);
      if (asked === "Secret" && service.web) {
        // The service's own page signs in, and its cookies are what the core asked for.
        const secret = await phone.signIn(service.web).catch(() => null);
        if (secret) await core.answerSignIn(service.slug, secret);
        else await core.cancelSignIn(service.slug);
      } else if (typeof asked === "object") {
        if ("Url" in asked) void phone.openUrl(asked.Url.url);
        if ("Window" in asked) void phone.openUrl(asked.Window.url);
      }
    };
    const go = async (request: SignInRequest) => {
      setBusy(true);
      setProblem(null);
      try {
        const account = await core.signIn(service.slug, request, ({ value }) => void answer(value));
        void phone.returnHere();
        await readAccounts();
        choose(account.slug);
        sheet.close();
        if (needsNotice(service.kind)) savingNotice();
      } catch (error) {
        setProblem(signInTrouble(error));
      }
      setPrompt(null);
      setBusy(false);
    };
    onCleanup(() => busy() && void core.cancelSignIn(service.slug));
    const only = (): SignInRequest => service.methods.includes("Default") ? "Default" : "Secret";
    const needsForm = form && !service.methods.includes("Default");
    const choices = () => { const asked = prompt(); return asked && typeof asked === "object" && "Accounts" in asked ? asked.Accounts : null; };
    const code = () => { const asked = prompt(); return asked && typeof asked === "object" && "Code" in asked ? asked.Code : null; };
    const key = () => WAYS[choices()!.kind.toLowerCase()] ?? "login-account";

    // A service with nothing to choose opens its page at once.
    createEffect(() => {
      if (service.methods.length === 1 && !form) void go(only());
    });
    return (
      <div class="sheet-form">
        <span class="service large"><ServiceIcon kind={service.kind} size={34} /></span>
        <h2>{t("login-choose-title", { provider: service.name })}</h2>
        <Show when={problem()}><p class="problem" role="alert">{problem()}</p></Show>
        <Switch>
          <Match when={choices()}>
            <p class="dim">{t(`${key()}-detail`)}</p>
            <div class="bleed"><For each={choices()!.choices}>
              {(choice) => <SheetRow label={choice.name} detail={choice.detail ?? undefined} onClick={() => void core.answerSignIn(service.slug, choice.id)} />}
            </For></div>
          </Match>
          <Match when={code()}>
            <p class="dim">{t("login-device-code", { url: code()!.url })}</p>
            <p class="code">{code()!.code}</p>
            <Button kind="primary" label={t("login-cookie-open", { provider: service.name })} onClick={() => void phone.openUrl(code()!.url)} />
          </Match>
          <Match when={busy()}><p class="dim">{t("settings-account-connecting")}</p><Loading /></Match>
          <Match when={needsForm}>
            <label class="field"><input inputmode="url" autocapitalize="off" autocorrect="off" value={server()} placeholder={t("login-server-hint")} aria-label={t("common-server-address")} onInput={(event) => setServer(event.currentTarget.value)} /></label>
            <label class="field"><input autocapitalize="off" autocorrect="off" autocomplete="username" value={name()} placeholder={t("login-username-hint")} aria-label={t("login-username-hint")} onInput={(event) => setName(event.currentTarget.value)} /></label>
            <label class="field"><input type="password" autocomplete="current-password" value={password()} placeholder={t("login-password-hint")} aria-label={t("login-password-hint")} onInput={(event) => setPassword(event.currentTarget.value)} /></label>
            <Button kind="primary" label={t("login-server-submit")} disabled={!server().trim() || !name().trim()} onClick={() => void go({ Credentials: { server: server().trim(), username: name().trim(), password: password(), name: null } })} />
            <Show when={service.quickConnect}>
              <Button label={t("login-quick-connect")} disabled={!server().trim()} onClick={() => void go({ Credentials: { server: server().trim(), username: "", password: "", name: null } })} />
            </Show>
          </Match>
          <Match when={true}>
            <Show when={service.methods.some((method) => method === "Default" || method === "Secret")}>
              <Button kind="primary" label={t("login-sign-in", { provider: service.name })} onClick={() => void go(only())} />
            </Show>
            <Show when={service.methods.includes("Anonymous")}><Button label={t("login-guest-use")} onClick={() => void go("Anonymous")} /></Show>
          </Match>
        </Switch>
      </div>
    );
  });
}
