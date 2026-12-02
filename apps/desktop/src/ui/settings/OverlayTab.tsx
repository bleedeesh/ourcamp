import { useEffect, useState } from "react";
import { Select } from "@ourcamp/ui/Select.tsx";
import type { Corner, OverlayPrefs } from "../../domain/overlay.ts";
import type { OverlayApi } from "../../engine/overlay-api.ts";
import { Switch } from "./SoundTab.tsx";
import { tr } from "@ourcamp/ui/i18n.ts";

const corners = (): readonly { readonly value: Corner; readonly label: string }[] => [
  { value: "topLeft", label: tr("Слева сверху", "Top left") },
  { value: "topCenter", label: tr("По центру сверху", "Top center") },
  { value: "topRight", label: tr("Справа сверху", "Top right") },
  { value: "bottomLeft", label: tr("Слева снизу", "Bottom left") },
  { value: "bottomCenter", label: tr("По центру снизу", "Bottom center") },
  { value: "bottomRight", label: tr("Справа снизу", "Bottom right") },
];

function message(e: unknown): string {
  return e instanceof Error ? e.message : String(e);
}

/** The overlay over games (ADR-0101): on or off, and where on the screen. */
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
      <h2 className="settings-section__title">{tr("Оверлей", "Overlay")}</h2>
      {prefs && (
        <>
          <Switch name={tr("Показывать оверлей", "Show the overlay")} on={prefs.enabled} onChange={(enabled) => change({ ...prefs, enabled })} />
          <span id="settings-overlay-corner" className="field__label">
            {tr("Место на экране", "Place on screen")}
          </span>
          <Select
            labelledBy="settings-overlay-corner"
            value={prefs.corner}
            options={corners()}
            onChange={(corner) => change({ ...prefs, corner })}
          />
          <Switch
            name={tr("Отключить список пользователей", "Hide the member list")}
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
        {tr(
          "Пока вы в голосовом канале, поверх всех окон видно, кто в канале и кто говорит, ваш микрофон и звук, а во время стрима — связь, разрешение и кадры в секунду. Значок микрофона подсвечивается, пока вас слышат. Без списка пользователей остаются только ваш микрофон, звук и стрим. Клики проходят сквозь оверлей. Игры в исключительном полноэкранном режиме его закрывают: выберите в игре «окно без рамки».",
          "While you’re in a voice channel, it shows on top of all windows who’s in the channel and who’s talking, your mic and sound, and during a stream — connection, resolution and frames per second. The mic icon lights up while you’re heard. Without the member list, only your mic, sound and stream remain. Clicks pass through the overlay. Games in exclusive fullscreen cover it: pick “borderless window” in the game.",
        )}
      </p>
    </section>
  );
}
