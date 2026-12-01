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
  /** The button, if there is one to press. */
  action: "Обновить" | "Повторить" | null;
}

/** "84 МБ", "1,5 МБ". */
export function megabytes(bytes: number): string {
  const mb = bytes / (1024 * 1024);
  const rounded = mb >= 10 ? Math.round(mb) : Math.round(mb * 10) / 10;
  return `${String(rounded).replace(".", ",")} МБ`;
}

/** The line to show, or `null` when there is nothing new. */
export function updateLine(status: UpdateStatus, kind: UpdateKind): UpdateLine | null {
  const offer = status.available;
  if (!offer) return null;
  const version = `версия ${offer.version}`;
  if (status.installing) return { text: `Устанавливается ${version}…`, action: null };
  if (status.progress !== null) {
    return { text: `Скачивается ${version}: ${Math.floor(status.progress * 100)} %`, action: null };
  }
  if (status.error) return { text: status.error, action: "Повторить" };
  const restart =
    kind === "server" ? " Установка перезапустит сервер: все в голосе отключатся на время установки." : "";
  return { text: `Доступна ${version} (${megabytes(offer.size)}).${restart}`, action: "Обновить" };
}
