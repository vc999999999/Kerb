import { createSignal } from "solid-js";

export type Locale = "en" | "zh";

const STORAGE_KEY = "kerb_locale_v1";

function readInitialLocale(): Locale {
  try {
    const saved = localStorage.getItem(STORAGE_KEY);
    if (saved === "zh" || saved === "en") return saved;
  } catch {
    // ignore storage failures
  }
  return "en";
}

const [locale, _setLocale] = createSignal<Locale>(readInitialLocale());

if (typeof document !== "undefined") {
  document.documentElement.lang = locale() === "zh" ? "zh-CN" : "en";
}

export { locale };

export function setLocale(next: Locale): void {
  _setLocale(next);
  if (typeof document !== "undefined") {
    document.documentElement.lang = next === "zh" ? "zh-CN" : "en";
  }
  try {
    localStorage.setItem(STORAGE_KEY, next);
  } catch {
    // ignore storage failures
  }
}

export function toggleLocale(): void {
  setLocale(locale() === "zh" ? "en" : "zh");
}

export function t(en: string, zh: string): string {
  return locale() === "zh" ? zh : en;
}
