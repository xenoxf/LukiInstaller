import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";

/**
 * Automatic system theme synchronisation.
 *
 * The visual themes live entirely in CSS custom properties keyed off
 * `[data-theme]`. This module only decides which value (`light`/`dark`) the
 * document gets, using several signals in order of safety:
 *
 *  1. The early inline script in `index.html` sets an initial value from the
 *     standard `prefers-color-scheme` media query (zero cost, no flash).
 *  2. The native backend performs a one-shot, best-effort detection that works
 *     around Linux desktops whose WebKit does not expose the GTK theme through
 *     the media query (Cinnamon, MATE, KDE config files, ...). A confident
 *     native result corrects the media value; `unknown` leaves it untouched.
 *  3. Live changes arrive from the `system-theme-changed` event (a single
 *     event-driven `gsettings monitor` when available) and from the media
 *     query itself. Window refocus acts as a cheap fallback for desktops
 *     without a monitor.
 *
 * There is intentionally no theme switch in the UI.
 */

export type Theme = "light" | "dark";

// Keep the <meta name="theme-color"> in sync with the CSS toolbar colours.
const THEME_COLOR: Record<Theme, string> = {
  light: "#e5e9e2",
  dark: "#232527",
};

let current: Theme = readDocumentTheme();
let lastNativeCheck = 0;
let nativeCheckInFlight = false;

function readDocumentTheme(): Theme {
  return document.documentElement.getAttribute("data-theme") === "dark" ? "dark" : "light";
}

function mediaPrefersDark(): boolean {
  return (
    typeof window !== "undefined" &&
    typeof window.matchMedia === "function" &&
    window.matchMedia("(prefers-color-scheme: dark)").matches
  );
}

function apply(theme: Theme) {
  const root = document.documentElement;
  if (current === theme && root.getAttribute("data-theme") === theme) return;
  current = theme;
  root.setAttribute("data-theme", theme);
  const meta = document.querySelector('meta[name="theme-color"]');
  if (meta) meta.setAttribute("content", THEME_COLOR[theme]);
}

/** Re-resolves the theme natively; falls back to the media query. */
async function reconcileWithSystem(force = false) {
  const now = Date.now();
  if (!force && (nativeCheckInFlight || now - lastNativeCheck < 1200)) return;
  lastNativeCheck = now;
  nativeCheckInFlight = true;
  try {
    const value = await invoke<string>("get_system_theme");
    if (value === "dark" || value === "light") {
      apply(value);
    } else {
      // Native side could not find a confident preference: trust the webview.
      apply(mediaPrefersDark() ? "dark" : "light");
    }
  } catch {
    // Plain browser / command unavailable.
    apply(mediaPrefersDark() ? "dark" : "light");
  } finally {
    nativeCheckInFlight = false;
  }
}

export function initTheme() {
  // Correct the early media-only decision as soon as native detection is ready.
  void reconcileWithSystem(true);

  // Standard, zero-cost live reaction where the WebView supports it.
  if (typeof window.matchMedia === "function") {
    const mq = window.matchMedia("(prefers-color-scheme: dark)");
    const onChange = (event: MediaQueryListEvent) => {
      apply(event.matches ? "dark" : "light");
      void reconcileWithSystem();
    };
    if (typeof mq.addEventListener === "function") {
      mq.addEventListener("change", onChange);
    } else if (typeof (mq as MediaQueryList).addListener === "function") {
      // Older WebKitGTK versions.
      (mq as MediaQueryList).addListener(onChange);
    }
  }

  // Native live theme changes (emitted only where a settings monitor exists).
  listen<string>("system-theme-changed", (event) => {
    const value = event.payload;
    if (value === "dark" || value === "light") apply(value);
    else void reconcileWithSystem(true);
  }).catch(() => {
    /* Events unavailable (e.g. running in a browser). */
  });

  // Fallback for KDE/Xfce and other desktops without a settings monitor.
  window.addEventListener("focus", () => void reconcileWithSystem());
  document.addEventListener("visibilitychange", () => {
    if (!document.hidden) void reconcileWithSystem();
  });
}
