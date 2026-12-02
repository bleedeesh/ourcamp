import { useState } from "react";
import { Select } from "@ourcamp/ui/Select.tsx";
import { tr, type Lang } from "@ourcamp/ui/i18n.ts";
import { useLang } from "@ourcamp/ui/LangRoot.tsx";
import { chooseLanguage } from "@ourcamp/ui/language.ts";

/** Each language named in itself: whoever cannot read the other one still finds theirs. */
const LANGUAGES: readonly { readonly value: Lang; readonly label: string }[] = [
  { value: "ru", label: "Русский" },
  { value: "en", label: "English" },
];

function message(e: unknown): string {
  return e instanceof Error ? e.message : String(e);
}

/** The interface language (ADR-0104): every window of the app switches at once. */
export function LanguageTab() {
  const lang = useLang();
  const [problem, setProblem] = useState<string | null>(null);

  const change = (next: Lang) => {
    setProblem(null);
    chooseLanguage(next).catch((e: unknown) => setProblem(message(e)));
  };

  return (
    <section className="settings-section">
      <h2 className="settings-section__title">{tr("Язык", "Language")}</h2>
      <span id="settings-language" className="field__label">
        {tr("Язык интерфейса", "Interface language")}
      </span>
      <Select labelledBy="settings-language" value={lang} options={LANGUAGES} onChange={change} />
      {problem !== null && (
        <p className="settings-section__error" role="alert">
          {problem}
        </p>
      )}
      <p className="settings-section__note">
        {tr(
          "Все окна OurCamp переключаются сразу. Пока язык не выбран, он берётся из системы.",
          "Every OurCamp window switches at once. Until you choose, the language follows the system.",
        )}
      </p>
    </section>
  );
}
