import { Fragment, useSyncExternalStore, type ReactNode } from "react";

import { lang, onLangChange, type Lang } from "./i18n.ts";

/** The current language, re-rendering on a switch. */
export function useLang(): Lang {
  return useSyncExternalStore(onLangChange, lang);
}

/**
 * Wraps a window's whole tree: a language switch remounts it, so every `tr` is made
 * again. Controllers live outside React and keep their state; open menus close.
 */
export function LangRoot({ children }: { children: ReactNode }) {
  return <Fragment key={useLang()}>{children}</Fragment>;
}
