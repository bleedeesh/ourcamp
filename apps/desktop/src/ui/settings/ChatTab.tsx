import { useEffect, useState } from "react";
import type { ChatWindowApi, ChatWindowPrefs } from "../../engine/chat-window-api.ts";
import { Switch } from "./SoundTab.tsx";

function message(e: unknown): string {
  return e instanceof Error ? e.message : String(e);
}

/** The chat window (ADR-0103): on its own, or attached to the main one. */
export function ChatTab({ api }: { api: ChatWindowApi }) {
  const [prefs, setPrefs] = useState<ChatWindowPrefs | null>(null);
  const [problem, setProblem] = useState<string | null>(null);

  useEffect(() => {
    void api.prefs().then(setPrefs, (e: unknown) => setProblem(message(e)));
  }, [api]);

  const change = (next: ChatWindowPrefs) => {
    setPrefs(next);
    setProblem(null);
    api.set(next).catch((e: unknown) => setProblem(message(e)));
  };

  return (
    <section className="settings-section">
      <h2 className="settings-section__title">Чат</h2>
      {prefs && (
        <Switch
          name="Прикрепить окно чата к главному окну"
          on={prefs.attached}
          onChange={(attached) => change({ ...prefs, attached })}
        />
      )}
      {problem !== null && (
        <p className="settings-section__error" role="alert">
          {problem}
        </p>
      )}
      <p className="settings-section__note">
        Прикреплённый чат стоит вплотную к главному окну и той же высоты: окна двигаются вместе, сворачиваются вместе и
        вместе уходят в трей. Справа, а если там нет места на экране, — слева.
      </p>
    </section>
  );
}
