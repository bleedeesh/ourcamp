import { tr } from "@ourcamp/ui/i18n.ts";
import type { LinkStatus } from "../engine/engine.ts";

/** The connection line of the bottom panel (ADR-0030): the ping, bars for the quality. */
export interface LinkView {
  /** "10 ms"; "Подключение…" before the first measurement, "Нет связи" when lost. */
  readonly text: string;
  /** The quality in words, for the tooltip and screen readers. */
  readonly quality: string;
  /** Lit bars of three. */
  readonly bars: 0 | 1 | 2 | 3;
  /** `pending` — grey bars: nothing measured yet, or the server is out of reach. */
  readonly tone: "good" | "weak" | "bad" | "pending";
}

function qualityOf(quality: LinkStatus["quality"]) {
  switch (quality) {
    case "excellent":
      return { quality: tr("Отличная связь", "Excellent connection"), bars: 3, tone: "good" } as const;
    case "good":
      return { quality: tr("Хорошая связь", "Good connection"), bars: 2, tone: "good" } as const;
    case "poor":
      return { quality: tr("Слабая связь", "Weak connection"), bars: 1, tone: "weak" } as const;
    case "lost":
      return { quality: tr("Связь потеряна", "Connection lost"), bars: 0, tone: "bad" } as const;
  }
}

/**
 * What the panel shows for the engine's report (`null` — just joined, nothing measured)
 * while the camp server is reachable (`online`) or not.
 */
export function linkView(link: LinkStatus | null, online = true): LinkView {
  // Before any number: the last ping means nothing while the connection is being restored.
  if (link?.reconnecting === true) {
    return {
      text: tr("Переподключение…", "Reconnecting…"),
      quality: tr("Связь прервалась — восстанавливаем", "Connection dropped — restoring it"),
      bars: 0,
      tone: "weak",
    };
  }
  if (link === null || link.rttMs === null) {
    return { text: tr("Подключение…", "Connecting…"), quality: tr("Связь проверяется", "Checking the connection"), bars: 0, tone: "pending" };
  }
  const { quality, bars, tone } = qualityOf(link.quality);
  if (link.quality === "lost") return { text: tr("Нет связи", "No connection"), quality, bars, tone };
  // A server on the same machine or LAN answers in under a millisecond.
  const text = link.rttMs < 1 ? "<1 ms" : `${link.rttMs} ms`;
  // The camp itself is out of reach: whatever the room last measured is no promise.
  if (!online) return { text, quality: tr("Нет связи с сервером", "Can’t reach the server"), bars, tone: "pending" };
  return { text, quality, bars, tone };
}
