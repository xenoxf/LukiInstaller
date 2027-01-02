import { invoke } from "@tauri-apps/api/core";
import { createSignal } from "solid-js";
import catalog from "./translations.json";

/**
 * Automatic internationalisation.
 *
 * The active language is never exposed as a setting: it is resolved from the
 * operating-system locale by the Rust backend (which shares the same JSON
 * catalog) and falls back to `navigator.language` when running in a plain
 * browser. Every call to `t()` reads a Solid signal, so the interface updates
 * itself if the resolved language changes.
 */

export type Language = keyof typeof catalog;
export type TranslationKey = keyof (typeof catalog)["es"];
type Vars = Record<string, string | number>;

const FALLBACK_LANGUAGE: Language = "en";
const SOURCE_LANGUAGE: Language = "es";

const dictionaries = catalog as unknown as Record<string, Record<string, string>>;
const availableLanguages = Object.keys(catalog) as Language[];

function isLanguage(value: string | null | undefined): value is Language {
  return !!value && (availableLanguages as string[]).includes(value);
}

/** Extracts the language subtag (`es` from `es-CO` / `es_CO.UTF-8`). */
export function languageSubtag(code: string | null | undefined): string | null {
  if (!code) return null;
  const base = code.split(/[.@]/)[0] ?? "";
  const subtag = base.split(/[_-]/)[0]?.toLowerCase();
  return subtag || null;
}

function navigatorLocale(): { language: Language; tag: string } {
  const tag =
    (typeof navigator !== "undefined" && (navigator.languages?.[0] || navigator.language)) ||
    FALLBACK_LANGUAGE;
  const subtag = languageSubtag(tag);
  return {
    language: isLanguage(subtag) ? subtag : FALLBACK_LANGUAGE,
    tag,
  };
}

const initial = navigatorLocale();
const [language, setLanguage] = createSignal<Language>(initial.language);
const [localeTag, setLocaleTag] = createSignal<string>(initial.tag);

export function getLocaleTag(): string {
  return localeTag();
}

function applyLocale(code: string | null | undefined, tag?: string | null) {
  const subtag = languageSubtag(code);
  const next: Language = isLanguage(subtag) ? subtag : FALLBACK_LANGUAGE;
  setLanguage(next);
  const resolvedTag = tag || (subtag ? tag : null) || next;
  setLocaleTag(resolvedTag);
  if (typeof document !== "undefined") {
    document.documentElement.setAttribute("lang", resolvedTag);
  }
}

/** Resolves the system locale through Tauri. Safe to call in a browser. */
export async function initI18n(): Promise<void> {
  try {
    const info = await invoke<{ language: string; tag: string }>("get_system_locale");
    applyLocale(info.language, info.tag);
  } catch {
    // Not running inside Tauri: keep the navigator-derived locale.
    const current = navigatorLocale();
    applyLocale(current.language, current.tag);
  }
}

/**
 * Translates a key. Placeholders use `{name}` syntax. Replacement is done via
 * split/join so values containing `$` (e.g. file paths) are treated literally.
 */
export function t(key: TranslationKey, vars?: Vars): string {
  const active = language();
  let value =
    dictionaries[active]?.[key] ??
    dictionaries[FALLBACK_LANGUAGE]?.[key] ??
    dictionaries[SOURCE_LANGUAGE]?.[key] ??
    key;

  if (vars) {
    for (const name of Object.keys(vars)) {
      const token = `{${name}}`;
      value = value.split(token).join(String(vars[name]));
    }
  }
  return value;
}
