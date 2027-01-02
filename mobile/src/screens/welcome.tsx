import { t } from "../i18n";
import { ServiceRows } from "../shell/signin";
import { Icon } from "../ui/icon";

/** The first page, before there is any account. */
export const Welcome = () => (
  <div class="welcome">
    <Icon name="sonora" size={64} class="filled" />
    <h1>{t("mobile-welcome-title")}</h1>
    <p class="dim">{t("mobile-welcome-detail")}</p>
    <ServiceRows />
  </div>
);
