// The window as data: mirrors `ServerStatus` of src-tauri/src/status.rs (ADR-0023, 0026).

import { NO_REACH, type Reach } from "./address.ts";

/** A member's role (ADR-0026); the owner — whoever runs this window — is no member. */
export type Role = "member" | "moderator" | "admin";

/** A channel of the camp: a campfire or a chat. */
export interface Channel {
  id: string;
  name: string;
  kind: "voice" | "text";
  afk: boolean;
}

export type Phase = { kind: "starting" } | { kind: "running" } | { kind: "failed"; message: string };

export interface Member {
  userId: string;
  name: string;
  role: Role;
  /** Campfire they sit at; null when not in voice. */
  campfire: string | null;
  /** Its id, to move them elsewhere (ADR-0028). */
  campfireId: string | null;
  micMuted: boolean;
  /** Forbidden to speak until lifted (ADR-0028). */
  silenced: boolean;
  /** Hash of their avatar (ADR-0035); null without one. */
  avatar: string | null;
}

/** How busy the camp is (ADR-0090). */
export interface Load {
  streams: number;
  /** kbit/s to the members: what fills the owner's upload. Null until measured, and always with an outside LiveKit. */
  sentKbps: number | null;
  receivedKbps: number | null;
}

export interface ServerStatus {
  phase: Phase;
  campName: string;
  address: string | null;
  fingerprint: string | null;
  joinLink: string | null;
  /** The camp's address alone (ADR-0040): the link while the camp is open. */
  openLink: string | null;
  /** Anyone with the address may come in. */
  open: boolean;
  /** Campfires and chats, in display order. */
  channels: Channel[];
  /** Admins first, then moderators, then by name. */
  members: Member[];
  livekitPid: number | null;
  /** Null until the camp runs. */
  load: Load | null;
  /** «Адрес для друзей» (ADR-0037). */
  reach: Reach;
}

export const STARTING: ServerStatus = {
  phase: { kind: "starting" },
  campName: "",
  address: null,
  fingerprint: null,
  joinLink: null,
  openLink: null,
  open: false,
  channels: [],
  members: [],
  livekitPid: null,
  load: null,
  reach: NO_REACH,
};

/** The line under the logo. */
export function headline(status: ServerStatus): string {
  switch (status.phase.kind) {
    case "starting":
      return "Сервер запускается…";
    case "failed":
      return "Сервер не запустился";
    case "running":
      return "Сервер работает";
  }
}

/** "3 в лагере · 1 у костра" — or a hint while nobody came yet. */
export function crowd(members: readonly Member[]): string {
  if (members.length === 0) return "Пока никого — отправьте друзьям ссылку";
  const seated = members.filter((m) => m.campfire !== null).length;
  const people = `${members.length} ${plural(members.length, "человек", "человека", "человек")} на сервере`;
  return seated === 0 ? people : `${people} · ${seated} в голосе`;
}

/** Voice status for the footer. */
export function voice(status: ServerStatus): string {
  if (status.phase.kind !== "running") return "Голос: —";
  return status.livekitPid === null ? "Голос: перезапускается…" : `Голос: работает (LiveKit, pid ${status.livekitPid})`;
}

/** "640 кбит/с", "1,2 Мбит/с". */
export function rate(kbps: number): string {
  if (kbps < 1000) return `${kbps} кбит/с`;
  return `${(kbps / 1000).toFixed(1).replace(".", ",")} Мбит/с`;
}

/** The load line under the headline (ADR-0090), or null when there is nothing to say. */
export function loadLine(load: Load | null): string | null {
  if (load === null) return null;
  const parts: string[] = [];
  if (load.sentKbps !== null) {
    parts.push(`Отдаёт ${rate(load.sentKbps)}`);
    if (load.receivedKbps !== null) parts.push(`принимает ${rate(load.receivedKbps)}`);
  }
  if (load.streams > 0) parts.push(`${load.streams} ${plural(load.streams, "стрим", "стрима", "стримов")}`);
  return parts.length === 0 ? null : parts.join(" · ");
}

/** Russian plural: 1 человек, 2 человека, 5 человек. */
export function plural(n: number, one: string, few: string, many: string): string {
  const tens = n % 100;
  const units = n % 10;
  if (tens >= 11 && tens <= 14) return many;
  if (units === 1) return one;
  if (units >= 2 && units <= 4) return few;
  return many;
}

/** Same limits as `oc_server::MAX_CAMP_NAME` / `MAX_CHANNEL_NAME`. */
export const MAX_CAMP_NAME = 48;
export const MAX_CHANNEL_NAME = 32;

/**
 * What is wrong with a name before it goes to the camp (which checks the same), or
 * null when it is fine. Counted in characters after trimming, as the server does.
 */
export function nameProblem(name: string, max: number): string | null {
  const length = [...name.trim()].length;
  if (length === 0) return "Введите название";
  if (length > max) return `Не длиннее ${max} символов`;
  return null;
}

/** Roles as the window names them. */
export const ROLE_LABEL: Record<Role, string> = {
  admin: "Админ",
  moderator: "Модератор",
  member: "Участник",
};
