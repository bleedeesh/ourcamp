// The overlay (ADR-0101): what its small window over games shows, worked out from what Rust
// sends. The page (`ui/overlay/OverlayApp.tsx`) only draws it.
import { tr } from "@ourcamp/ui/i18n.ts";
import type { CampState } from "../engine/camp-api.ts";
import type { LinkStatus, MemberLevel, ParticipantsUpdate } from "../engine/engine.ts";
import { avatarColor } from "./roster.ts";
import type { AvatarPerson, UserId } from "./types.ts";

/** Must match `SELF_EVENT` in `src-tauri/src/overlay.rs`. */
export const SELF_EVENT = "voice://self";
/** Must match `SENDING_EVENT` there. */
export const SENDING_EVENT = "voice://sending";
/** Must match `PREFS_EVENT` there. */
export const PREFS_EVENT = "overlay://prefs";

export type Corner = "topLeft" | "topCenter" | "topRight" | "bottomLeft" | "bottomCenter" | "bottomRight";

/** The settings' choice, as `OverlayPrefs` in Rust. */
export interface OverlayPrefs {
  readonly enabled: boolean;
  readonly corner: Corner;
  /** Only your microphone, sound and stream: no one's names over the game. */
  readonly hidePeople: boolean;
}

/** Your microphone and sound, as `OwnVoice` in Rust. */
export interface OwnVoice {
  readonly micMuted: boolean;
  readonly deafened: boolean;
}

/** What your stream sends, as `SendingNow` in Rust: its pictures' height and how many a second. */
export interface SendingNow {
  readonly height: number;
  readonly fps: number;
}

/** The state of the moment, for a window that has just opened (`overlay_now`). */
export interface OverlayNow {
  readonly corner: Corner;
  readonly hidePeople: boolean;
  readonly own: OwnVoice;
  readonly streaming: boolean;
  readonly participants: ParticipantsUpdate | null;
  readonly link: LinkStatus | null;
}

/** One row of the overlay. */
export interface OverlayPerson {
  readonly person: AvatarPerson;
  readonly speaking: boolean;
  /** Their microphone is off (yours: as you set it). */
  readonly micMuted: boolean;
  readonly self: boolean;
}

/** As many rows as fit a corner without covering the game; the rest is "+N". */
export const OVERLAY_ROWS = 8;

/**
 * Who is in your channel, you first, as the room has them; names and avatars from the
 * camp's snapshot when it knows the person, else the room's name.
 */
export function overlayPeople(
  participants: ParticipantsUpdate | null,
  levels: readonly MemberLevel[],
  state: CampState | null,
  own: OwnVoice,
): OverlayPerson[] {
  if (!participants) return [];
  const speaking = new Set(levels.filter((l) => l.speaking).map((l) => l.userId));
  const person = (userId: UserId, name: string): AvatarPerson => {
    const info = state?.members.find((m) => m.userId === userId);
    return { id: userId, name: info?.name ?? name, color: avatarColor(userId), avatar: info?.avatar ?? null };
  };
  const me = state?.members.find((m) => m.userId === participants.selfId);
  return [
    {
      person: person(participants.selfId, me?.name ?? tr("Вы", "You")),
      // A muted microphone may still hear you: the ring says what the others hear.
      speaking: !own.micMuted && speaking.has(participants.selfId),
      micMuted: own.micMuted,
      self: true,
    },
    ...participants.members.map((m) => ({
      person: person(m.userId, m.name),
      speaking: !m.micMuted && speaking.has(m.userId),
      micMuted: m.micMuted,
      self: false,
    })),
  ];
}

/** The rows that fit, and how many more there are; a single extra row is shown, not "+1". */
export function fitRows<T>(rows: readonly T[], max = OVERLAY_ROWS): { readonly shown: readonly T[]; readonly more: number } {
  const shown = rows.length > max ? max - 1 : rows.length;
  return { shown: rows.slice(0, shown), more: rows.length - shown };
}

/** "1080p · 60 fps", the stream's numbers in the overlay. */
export function sendingText(sending: SendingNow | null): string {
  if (!sending || sending.height === 0) return tr("Запуск…", "Starting…");
  return `${sending.height}p · ${sending.fps} fps`;
}

/** How many of three bars the connection lights. */
export function signalBars(link: LinkStatus | null): 0 | 1 | 2 | 3 {
  if (!link || link.reconnecting) return 0;
  switch (link.quality) {
    case "excellent":
      return 3;
    case "good":
      return 2;
    case "poor":
      return 1;
    case "lost":
      return 0;
  }
}

/** The bars' words, for a reader of the screen and the tooltip. */
export function signalText(link: LinkStatus | null): string {
  if (!link) return tr("Связь: ещё неизвестно", "Connection: not known yet");
  if (link.reconnecting) return tr("Связь: переподключение", "Connection: reconnecting");
  const ping = link.rttMs === null ? "" : `, ${link.rttMs} ${tr("мс", "ms")}`;
  const words = {
    excellent: tr("отличная", "excellent"),
    good: tr("хорошая", "good"),
    poor: tr("слабая", "weak"),
    lost: tr("потеряна", "lost"),
  } as const;
  return `${tr("Связь", "Connection")}: ${words[link.quality]}${ping}`;
}

/** Your microphone's icon lights up while the others hear you: speaking, and not muted. */
export function ownSpeaking(participants: ParticipantsUpdate | null, levels: readonly MemberLevel[], own: OwnVoice): boolean {
  if (!participants || own.micMuted) return false;
  return levels.some((l) => l.userId === participants.selfId && l.speaking);
}
