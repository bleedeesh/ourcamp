import { useEffect, useState } from "react";
import type { CueSettings, SoundApi, SoundSettings } from "../../engine/sound-api.ts";
import { Switch } from "./SoundTab.tsx";
import { tr } from "@ourcamp/ui/i18n.ts";

const cues = (): readonly { readonly id: keyof CueSettings; readonly name: string }[] => [
  { id: "micOff", name: tr("Микрофон выключен", "Mic muted") },
  { id: "micOn", name: tr("Микрофон включён", "Mic unmuted") },
  { id: "joined", name: tr("Вход в канал", "Joining a channel") },
  { id: "left", name: tr("Выход из канала", "Leaving a channel") },
  { id: "streamStarted", name: tr("Начало стрима", "Stream started") },
  { id: "streamStopped", name: tr("Конец стрима", "Stream ended") },
  { id: "viewerJoined", name: tr("Зритель пришёл на ваш стрим", "A viewer joined your stream") },
  { id: "viewerLeft", name: tr("Зритель ушёл с вашего стрима", "A viewer left your stream") },
];

function message(e: unknown): string {
  return e instanceof Error ? e.message : String(e);
}

/** Which event sounds play (ADR-0075). Turning one on lets you hear it. */
export function NotificationsTab({ api }: { api: SoundApi }) {
  const [sound, setSound] = useState<SoundSettings | null>(null);
  const [problem, setProblem] = useState<string | null>(null);

  useEffect(() => {
    void api.settings().then(setSound, (e: unknown) => setProblem(message(e)));
    return api.onChanged(setSound);
  }, [api]);

  const change = (cues: CueSettings) => {
    setProblem(null);
    api.setCues(cues).then(setSound, (e: unknown) => setProblem(message(e)));
  };

  return (
    <section className="settings-section">
      <h2 className="settings-section__title">{tr("Уведомления", "Notifications")}</h2>
      {sound &&
        cues().map((cue) => (
          <Switch
            key={cue.id}
            name={cue.name}
            on={sound.cues[cue.id]}
            onChange={(on) => change({ ...sound.cues, [cue.id]: on })}
          />
        ))}
      {problem !== null && (
        <p className="settings-section__error" role="alert">
          {problem}
        </p>
      )}
      <p className="settings-section__note">
        {tr(
          "Включённый звук сразу прозвучит. Пока звук приложения выключен, сигналов тоже нет.",
          "A sound plays as soon as you turn it on. While the app is deafened, there are no sounds either.",
        )}
      </p>
    </section>
  );
}
