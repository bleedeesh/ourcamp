// Where a window's language comes from (ADR-0104). In the apps Rust keeps the choice
// (`language.json` in the data folder) and tells every window of a switch; in the
// browser's demo it lives in localStorage.
import { invoke } from "@tauri-apps/api/core";

import { isLang, setLang, systemLang, type Lang } from "./i18n.ts";
import { subscribe } from "./tauri-events.ts";

const DEMO_KEY = "oc.lang";
const inTauri = () => typeof window !== "undefined" && "__TAURI_INTERNALS__" in window;

/** Sets the window's language before its first render, then follows switches. */
export async function startLanguage(): Promise<void> {
  if (inTauri()) {
    const current = await invoke<Lang>("language_get").catch(() => null);
    if (isLang(current)) setLang(current);
    subscribe<Lang>("language://changed", (next) => {
      if (isLang(next)) setLang(next);
    });
    return;
  }
  const stored = window.localStorage.getItem(DEMO_KEY);
  setLang(isLang(stored) ? stored : systemLang(navigator.language));
  window.addEventListener("storage", (e) => {
    if (e.key === DEMO_KEY && isLang(e.newValue)) setLang(e.newValue);
  });
}

/** The user chose a language: kept, and every window of the app switches. */
export async function chooseLanguage(next: Lang): Promise<void> {
  if (inTauri()) {
    await invoke("language_set", { language: next });
  } else {
    window.localStorage.setItem(DEMO_KEY, next);
  }
  setLang(next);
}
