import { useEffect, useState } from "react";
import type { ChatWindowApi, ChatWindowPrefs } from "../../engine/chat-window-api.ts";
import { Switch } from "./SoundTab.tsx";
import { tr } from "@ourcamp/ui/i18n.ts";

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
      <h2 className="settings-section__title">{tr("Чат", "Chat")}</h2>
      {prefs && (
        <Switch
          name={tr("Прикрепить окно чата к главному окну", "Attach the chat window to the main window")}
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
        {tr(
          "Прикреплённый чат стоит вплотную к главному окну и той же высоты: окна двигаются вместе, сворачиваются вместе и вместе уходят в трей. Справа, а если там нет места на экране, — слева.",
          "The attached chat sits right next to the main window at the same height: the windows move, minimize and go to the tray together. On the right, or on the left if there’s no room on the screen.",
        )}
      </p>
    </section>
  );
}
