import { useEffect, useState } from "react";
import { Select } from "@ourcamp/ui/Select.tsx";
import type { Corner, OverlayPrefs } from "../../domain/overlay.ts";
import type { OverlayApi } from "../../engine/overlay-api.ts";
import { Switch } from "./SoundTab.tsx";

const CORNERS: readonly { readonly value: Corner; readonly label: string }[] = [
  { value: "topLeft", label: "Слева сверху" },
  { value: "topRight", label: "Справа сверху" },
  { value: "bottomLeft", label: "Слева снизу" },
  { value: "bottomRight", label: "Справа снизу" },
];

function message(e: unknown): string {
  return e instanceof Error ? e.message : String(e);
}

/** The overlay over games (ADR-0101): on or off, and in which corner. */
export function OverlayTab({ api }: { api: OverlayApi }) {
  const [prefs, setPrefs] = useState<OverlayPrefs | null>(null);
  const [problem, setProblem] = useState<string | null>(null);

  useEffect(() => {
    void api.prefs().then(setPrefs, (e: unknown) => setProblem(message(e)));
  }, [api]);

  const change = (next: OverlayPrefs) => {
    setPrefs(next);
    setProblem(null);
    api.set(next).catch((e: unknown) => setProblem(message(e)));
  };

  return (
    <section className="settings-section">
      <h2 className="settings-section__title">Оверлей</h2>
      {prefs && (
        <>
          <Switch name="Показывать оверлей" on={prefs.enabled} onChange={(enabled) => change({ ...prefs, enabled })} />
          <span id="settings-overlay-corner" className="field__label">
            Угол экрана
          </span>
          <Select
            labelledBy="settings-overlay-corner"
            value={prefs.corner}
            options={CORNERS}
            onChange={(corner) => change({ ...prefs, corner })}
          />
          <Switch
            name="Отключить список пользователей"
            on={prefs.hidePeople}
            onChange={(hidePeople) => change({ ...prefs, hidePeople })}
          />
        </>
      )}
      {problem !== null && (
        <p className="settings-section__error" role="alert">
          {problem}
        </p>
      )}
      <p className="settings-section__note">
        Пока вы в голосовом канале, поверх всех окон видно, кто в канале и кто говорит, ваш микрофон и звук, а во время
        стрима — связь, разрешение и кадры в секунду. Значок микрофона подсвечивается, пока вас слышат. Без списка
        пользователей остаются только ваш микрофон, звук и стрим. Клики проходят сквозь оверлей. Игры в исключительном полноэкранном
        режиме его закрывают: выберите в игре «окно без рамки».
      </p>
    </section>
  );
}
