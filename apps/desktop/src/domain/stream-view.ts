import { plural, tr } from "@ourcamp/ui/i18n.ts";
import type { CampState } from "../engine/camp-api.ts";
import { avatarColor } from "./roster.ts";
import type { AvatarPerson, UserId } from "./types.ts";
import { MAX_VOLUME } from "./volume.ts";

/** The numbers of the viewer's panel, as Rust reports them (ADR-0053). */
export interface ViewStatus {
  /** Pictures are arriving. */
  readonly live: boolean;
  /** Height of the picture. */
  readonly height: number;
  /** Pictures in the last second. */
  readonly fps: number;
  /** What the picture brought in the last second, kbit/s; 0 for your own stream (ADR-0120). */
  readonly kbps: number;
  /** Who is watching: you first, then the others (ADR-0100). */
  readonly watchers: readonly UserId[];
  /** The stream comes with sound. */
  readonly sound: boolean;
}

/** Who the window shows, and how it is going. */
export interface StreamView {
  readonly userId: string;
  readonly name: string;
  readonly status: ViewStatus;
}

/**
 * The person on the panel as the camp's snapshot has them: their avatar, and their name as
 * it is now. Without a snapshot, or if they are not in it, the name the window opened with.
 */
export function streamerOf(state: CampState | null, userId: UserId, name: string): AvatarPerson {
  const info = state?.members.find((m) => m.userId === userId);
  return { id: userId, name: info?.name ?? name, color: avatarColor(userId), avatar: info?.avatar ?? null };
}

/** How many avatars the panel's group shows before "+N". */
export const WATCHER_FACES = 5;

/** The panel's group of viewers: the first faces, and how many more there are. */
export function watcherGroup(
  state: CampState | null,
  watchers: readonly UserId[],
): { readonly faces: readonly AvatarPerson[]; readonly more: number } {
  // With one more than fits, the last face would only become "+1": show it instead.
  const shown = watchers.length > WATCHER_FACES ? WATCHER_FACES - 1 : watchers.length;
  return {
    faces: watchers.slice(0, shown).map((id) => streamerOf(state, id, tr("Участник", "Member"))),
    more: watchers.length - shown,
  };
}

/** "1080p · 60 fps · 24 Мбит/с"; empty until there is a picture. The bitrate is what came (ADR-0120). */
export function qualityText(status: ViewStatus): string {
  if (!status.live || status.height === 0) return "";
  const base = `${status.height}p · ${status.fps} fps`;
  return status.kbps > 0 ? `${base} · ${mbitText(status.kbps)}` : base;
}

/** kbit/s as "24 Мбит/с", "2,5 Мбит/с" under 10, "800 кбит/с" under one; "24 Mbit/s". */
export function mbitText(kbps: number): string {
  if (kbps < 1000) return `${Math.round(kbps)} ${tr("кбит/с", "kbit/s")}`;
  const mbit = kbps / 1000;
  const shown = mbit < 10 ? (Math.round(mbit * 10) / 10).toString() : Math.round(mbit).toString();
  return tr(`${shown.replace(".", ",")} Мбит/с`, `${shown} Mbit/s`);
}

/** "1 смотрит", "2 смотрят", "21 смотрит": the verb agrees with the number; "3 watching". */
export function viewersText(viewers: number): string {
  return `${viewers} ${plural(viewers, ["смотрит", "смотрят", "смотрят"], ["watching", "watching"])}`;
}

/** What the page shows in the picture's place while there is no picture. */
export function waitingText(status: ViewStatus, seen: boolean): string {
  if (status.live) return "";
  return seen ? tr("Стрим закончился", "The stream has ended") : tr("Подключаемся к стриму…", "Connecting to the stream…");
}

/** What the volume of streams starts at, as in the mockup. */
export const DEFAULT_STREAM_VOLUME = 70;

/** As loud as a person's own volume goes (ADR-0064). */
export const MAX_STREAM_VOLUME = MAX_VOLUME;

const STREAM_VOLUME_KEY = "ourcamp.streamVolume";

/** The volume of streams as last set on this device; browser storage may fail, or lie. */
export function readStreamVolume(storage: Pick<Storage, "getItem">): number {
  try {
    const stored = storage.getItem(STREAM_VOLUME_KEY);
    const volume = stored === null ? Number.NaN : Number(stored);
    return Number.isFinite(volume) && volume >= 0 && volume <= MAX_STREAM_VOLUME ? volume : DEFAULT_STREAM_VOLUME;
  } catch {
    return DEFAULT_STREAM_VOLUME;
  }
}

/** A failed write costs only the memory of this value. */
export function saveStreamVolume(storage: Pick<Storage, "setItem">, volume: number): void {
  try {
    storage.setItem(STREAM_VOLUME_KEY, String(volume));
  } catch {
    // Nothing to do: the sound itself is already at this volume.
  }
}

/** The picture's rectangle in the window's pixels, from the page's CSS pixels. */
export function physicalRect(
  rect: { readonly left: number; readonly top: number; readonly width: number; readonly height: number },
  scale: number,
): { x: number; y: number; width: number; height: number } {
  const x = Math.round(rect.left * scale);
  const y = Math.round(rect.top * scale);
  // From the rounded edges: two neighbours never leave a gap between them.
  return {
    x,
    y,
    width: Math.round((rect.left + rect.width) * scale) - x,
    height: Math.round((rect.top + rect.height) * scale) - y,
  };
}
