import { invoke } from "@tauri-apps/api/core";
import { useEffect, useState } from "react";
import { subscribe } from "./tauri-events.ts";
import { updateLine, type UpdateKind, type UpdateStatus } from "./update.ts";

/** Must match `UPDATE_EVENT` in both apps' `updates.rs`. */
const UPDATE_EVENT = "app://update";

function inTauri(): boolean {
  return typeof window !== "undefined" && "__TAURI_INTERNALS__" in window;
}

/**
 * A line about a new version, with its button (ADR-0082). Nothing installs until it is
 * pressed. Outside the app (the layout in a browser) there are no updates to show.
 */
export function UpdateBar({ kind }: { kind: UpdateKind }) {
  const [status, setStatus] = useState<UpdateStatus | null>(null);
  useEffect(() => {
    if (!inTauri()) return;
    const stop = subscribe<UpdateStatus>(UPDATE_EVENT, setStatus);
    void invoke<UpdateStatus>("update_status").then(setStatus, () => {});
    return stop;
  }, []);
  const line = status && updateLine(status, kind);
  if (!line) return null;
  // The command fails only with what the status already shows.
  const install = () => void invoke("update_install").catch(() => {});
  return (
    <div className="update-bar" role="status" title={status.available?.notes || undefined}>
      <span className="update-bar__text">{line.text}</span>
      {line.action && (
        <button type="button" className="update-bar__action" onClick={install}>
          {line.action}
        </button>
      )}
    </div>
  );
}
