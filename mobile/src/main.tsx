import { render } from "solid-js/web";
import { language, speak } from "./i18n";
import { App } from "./shell/app";
import { followAccounts } from "./state/accounts";
import { followDownloads } from "./state/downloads";
import { followLibrary } from "./state/library";
import { followPlayer } from "./state/player";
import { followSaves } from "./state/saves";
import { wearTheme } from "./theme";
import "./theme.css";
import "./app.css";

// Long presses open Sonora's menus, never the web view's.
addEventListener("contextmenu", (event) => event.preventDefault());

render(() => {
  wearTheme();
  followAccounts();
  followLibrary();
  followDownloads();
  followSaves();
  followPlayer();
  return <App />;
}, document.getElementById("app")!);
void speak(language());
