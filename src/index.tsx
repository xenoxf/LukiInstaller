/* @refresh reload */
import { render } from "solid-js/web";
import App from "./App";
import { initI18n } from "./i18n";
import { initTheme } from "./theme";

// Both initialise from the operating system automatically; neither exposes
// any user-facing setting.
initTheme();
void initI18n();

render(() => <App />, document.getElementById("root") as HTMLElement);
