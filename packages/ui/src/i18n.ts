// The interface language (ADR-0104): Russian or English, one per window, switched live.
// Every text is written in both languages where it is used: `tr("Открыть", "Open")`.
// Pure module: no React, no Tauri — domain code and tests use it as is.

export type Lang = "ru" | "en";

export const LANGS: readonly Lang[] = ["ru", "en"];

let current: Lang = "ru";
const listeners = new Set<() => void>();

/** The language texts are made in now. */
export function lang(): Lang {
  return current;
}

/** Switches the window; components re-render through `useLang` (`LangRoot`). */
export function setLang(next: Lang): void {
  if (next === current) return;
  current = next;
  if (typeof document !== "undefined") document.documentElement.lang = next;
  for (const listener of listeners) listener();
}

export function onLangChange(listener: () => void): () => void {
  listeners.add(listener);
  return () => listeners.delete(listener);
}

/** The text for the current language. */
export function tr(ru: string, en: string): string {
  return current === "en" ? en : ru;
}

/** 1 стрим, 2 стрима, 5 стримов / 1 stream, 2 streams — the word only. */
export function plural(n: number, ru: readonly [string, string, string], en: readonly [string, string]): string {
  if (current === "en") return n === 1 ? en[0] : en[1];
  const tens = Math.abs(n) % 100;
  const units = Math.abs(n) % 10;
  if (tens >= 11 && tens <= 14) return ru[2];
  if (units === 1) return ru[0];
  if (units >= 2 && units <= 4) return ru[1];
  return ru[2];
}

/** Russian for a Russian system, English otherwise (`navigator.language` and the like). */
export function systemLang(tag: string | undefined): Lang {
  return tag?.toLowerCase().startsWith("ru") ? "ru" : "en";
}

export function isLang(value: unknown): value is Lang {
  return value === "ru" || value === "en";
}
