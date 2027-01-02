import { For, Show } from "solid-js";
import { t } from "../i18n";
import { account, accounts, choose } from "../state/accounts";
import { overall } from "../state/downloads";
import { open } from "../state/router";
import { Cover } from "../ui/cover";
import { DownloadMark } from "../ui/download";
import { Icon, ServiceIcon } from "../ui/icon";
import { raise, SheetRow } from "../ui/sheet";

/** The listener's face, which leads to their accounts, downloads and settings. What is on its way
 *  to the phone stands beside it. */
export const AccountButton = () => (
  <>
    <Show when={overall() !== null}>
      <button class="icon-button press arrives" aria-label={t("mobile-downloads-open")} onClick={() => open({ at: "downloads" })}>
        <DownloadMark progress={{ state: "Running", share: overall()! }} size={24} />
      </button>
    </Show>
    <button class="avatar press" aria-label={t("tool-account")} onClick={accountMenu}>
      <Cover address={account()?.avatar} icon="user-round" round eager />
    </button>
  </>
);

function accountMenu() {
  raise((sheet) => {
    const then = (run: () => void) => () => { sheet.close(); run(); };
    return (
      <>
        <h2 class="sheet-title">{t("mobile-switch-account")}</h2>
        <For each={accounts()}>
          {(one) => (
            <SheetRow icon={<span class="sheet-tile"><ServiceIcon kind={one.kind} size={22} /></span>} label={one.service}
              detail={one.away && !one.opening ? t("login-offline-title") : one.name}
              end={<Show when={one.slug === account()?.slug}><Icon name="check" size={20} /></Show>}
              onClick={then(() => choose(one.slug))} />
          )}
        </For>
        <SheetRow icon={<Icon name="plus" size={21} />} label={t("mobile-add-service")} onClick={then(() => open({ at: "setting", page: "accounts" }))} />
        <hr />
        <Show when={account()?.page}>
          <SheetRow icon={<Icon name="user-round" size={21} />} label={t("account-view")} onClick={then(() => {
            const { provider, id, name, cover } = account()!.page!;
            open({ at: "user", provider, id, name, cover });
          })} />
        </Show>
        <SheetRow icon={<Icon name="download" size={21} />} label={t("settings-group-downloads")} onClick={then(() => open({ at: "downloads" }))} />
        <SheetRow icon={<Icon name="users-round" size={21} />} label={t("settings-group-sessions")} onClick={then(() => open({ at: "setting", page: "sessions" }))} />
        <SheetRow icon={<Icon name="settings" size={21} />} label={t("nav-settings")} onClick={then(() => open({ at: "settings" }))} />
      </>
    );
  });
}
