import { Select } from "@ourcamp/ui/Select.tsx";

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
          Сколько интернета отдать серверу
        </span>
        <Select id="upload" labelledBy="upload-label" value={value} options={uploadEntries()} onChange={pick} />
        <span className="address__hint" role="status">
          {streamLimitText(load)}
        </span>
        {load.uploadTight && <span className="address__note">Канала мало: стрим может мешать голосу.</span>}
        <span className="address__hint">
          Это скорость отдачи, а не скачивания: в тарифе обычно пишут скачивание. Можно указать меньше, чем есть, — остальное останется вам.
        </span>
        {error && <span className="name-edit__error">{error}</span>}
      </div>
    </section>
  );
}
