import { Select } from "@ourcamp/ui/Select.tsx";
import { tr } from "@ourcamp/ui/i18n.ts";

import type { ServerApi } from "../api.ts";
import { ceilingCostText, ceilingEntries, qualityName, type CeilingRow, type Load } from "../status.ts";
import { useAction } from "./CampSettings.tsx";

/**
 * «Битрейт стримов» (ADR-0122): the most each quality may send. Apps stream by these, and
 * the limit of streams follows the heaviest; the text under the table says what a stream costs.
 */
export function BitrateCard({ load, api }: { load: Load; api: ServerApi }) {
  const [error, run] = useAction();
  const pick = (row: CeilingRow, next: string) => {
    const mbps = Number(next);
    if (mbps === row.mbps) return;
    void run(() => api.setCeiling(row.height, row.fps, mbps === row.defaultMbps ? null : mbps));
  };

  return (
    <section className="card">
      <div className="upload">
        <span id="bitrate-label" className="address__label">
          {tr("Битрейт стримов", "Stream bitrate")}
        </span>
        <div className="bitrate" role="group" aria-labelledby="bitrate-label">
          {load.ceilings.map((row) => {
            const id = `bitrate-${row.height}-${row.fps}`;
            return (
              <div className="bitrate__row" key={id}>
                <span id={`${id}-label`} className="bitrate__quality">
                  {qualityName(row)}
                </span>
                <Select
                  id={id}
                  labelledBy={`${id}-label`}
                  value={String(row.mbps)}
                  options={ceilingEntries(row)}
                  onChange={(next) => pick(row, next)}
                />
              </div>
            );
          })}
        </div>
        <span className="address__hint" role="status">
          {ceilingCostText(load)}
        </span>
        <span className="address__hint">
          {tr(
            "Это потолок: на простой картинке кодировщик тратит меньше. Новые значения действуют для стримов, начатых после изменения.",
            "This is a ceiling: on a simple picture the encoder spends less. New values apply to streams started after the change.",
          )}
        </span>
        {error && <span className="name-edit__error">{error}</span>}
      </div>
    </section>
  );
}
