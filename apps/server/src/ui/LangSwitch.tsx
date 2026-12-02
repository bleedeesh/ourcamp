import { LANGS, tr, type Lang } from "@ourcamp/ui/i18n.ts";
import { useLang } from "@ourcamp/ui/LangRoot.tsx";
import { chooseLanguage } from "@ourcamp/ui/language.ts";

const SHORT: Record<Lang, string> = { ru: "RU", en: "EN" };

/** The quick language switch in the title bar (ADR-0104): one click, kept for next time. */
export function LangSwitch() {
  const current = useLang();
  return (
    <div className="lang-switch" role="group" aria-label={tr("Язык", "Language")}>
      {LANGS.map((lang) => (
        <button
          key={lang}
          type="button"
          className="lang-switch__option"
          aria-pressed={lang === current}
          onClick={() => {
            if (lang !== current) void chooseLanguage(lang).catch((e: unknown) => console.error(e));
          }}
        >
          {SHORT[lang]}
        </button>
      ))}
    </div>
  );
}
