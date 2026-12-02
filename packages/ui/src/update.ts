import { lang, tr } from "./i18n.ts";

/** What `oc_update::Status` says (ADR-0082). Must match its serde shape. */
export interface UpdateStatus {
  available: { version: string; notes: string; size: number } | null;
  /** 0 to 1 while downloading. */
  progress: number | null;
  installing: boolean;
  error: string | null;
}

/** Which window: the server's restart costs everyone their voice for a while. */
export type UpdateKind = "client" | "server";

export interface UpdateLine {
  text: string;
  /** The button's text, if there is one to press. */
  action: string | null;
}

/** "84 МБ", "1,5 МБ" / "84 MB", "1.5 MB". */
export function megabytes(bytes: number): string {
  const mb = bytes / (1024 * 1024);
  const rounded = mb >= 10 ? Math.round(mb) : Math.round(mb * 10) / 10;
  return lang() === "en" ? `${rounded} MB` : `${String(rounded).replace(".", ",")} МБ`;
}

/** The line to show, or `null` when there is nothing new. */
export function updateLine(status: UpdateStatus, kind: UpdateKind): UpdateLine | null {
  const offer = status.available;
  if (!offer) return null;
  const v = offer.version;
  if (status.installing) return { text: tr(`Устанавливается версия ${v}…`, `Installing version ${v}…`), action: null };
  if (status.progress !== null) {
    const percent = Math.floor(status.progress * 100);
    return { text: tr(`Скачивается версия ${v}: ${percent} %`, `Downloading version ${v}: ${percent}%`), action: null };
  }
  if (status.error) return { text: status.error, action: tr("Повторить", "Retry") };
  const restart =
    kind === "server"
      ? tr(
          " Установка перезапустит сервер: все в голосе отключатся на время установки.",
          " Installing restarts the server: everyone in voice drops out until it’s done.",
        )
      : "";
  const size = megabytes(offer.size);
  return {
    text: tr(`Доступна версия ${v} (${size}).${restart}`, `Version ${v} is available (${size}).${restart}`),
    action: tr("Обновить", "Update"),
  };
}
