import { Select } from "@ourcamp/ui/Select.tsx";
import { tr } from "@ourcamp/ui/i18n.ts";

import type { ServerApi } from "../api.ts";
import { streamLimitText, uploadEntries, type Load } from "../status.ts";
import { useAction } from "./CampSettings.tsx";

/**
 * «Интернет сервера» (ADR-0091): how much upload the owner gives the server. The camp
 * counts the limit of streams from it; the text under the list says what it came to.
 */
export function UploadCard({ load, api }: { load: Load; api: ServerApi }) {
  const [error, run] = useAction();
  const value = load.uploadMbps === null ? "unset" : String(load.uploadMbps);
  const pick = (next: string) => {
    if (next === value) return;
    void run(() => api.setUpload(next === "unset" ? null : Number(next)));
  };

  return (
    <section className="card">
      <div className="upload">
        <span id="upload-label" className="address__label">
          {tr("Сколько интернета отдать серверу", "Upload to give the server")}
        </span>
        <Select id="upload" labelledBy="upload-label" value={value} options={uploadEntries()} onChange={pick} />
        <span className="address__hint" role="status">
          {streamLimitText(load)}
        </span>
        {load.uploadTight && <span className="address__note">{tr("Канала мало: стрим может мешать голосу.", "Not much bandwidth: a stream may get in the way of voice.")}</span>}
        <span className="address__hint">
          {tr(
            "Это скорость отдачи, а не скачивания: в тарифе обычно пишут скачивание. Можно указать меньше, чем есть, — остальное останется вам.",
            "This is upload speed, not download: internet plans usually state download. You can set less than you have — the rest stays yours.",
          )}
        </span>
        {error && <span className="name-edit__error">{error}</span>}
      </div>
    </section>
  );
}
