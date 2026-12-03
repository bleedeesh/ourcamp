// The window as data: mirrors `ServerStatus` of src-tauri/src/status.rs (ADR-0023, 0026).

import { plural as words, tr } from "@ourcamp/ui/i18n.ts";

import { NO_REACH, type Reach } from "./address.ts";

/** A member's role (ADR-0026); the owner — whoever runs this window — is no member. */
export type Role = "member" | "moderator" | "admin";

/** A channel of the camp: a campfire or a chat. */
export interface Channel {
  id: string;
  name: string;
  kind: "voice" | "text";
  afk: boolean;
  /** A closed campfire (ADR-0098). */
  closed: boolean;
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
  /** Upload the owner gives the server, Mbit/s (ADR-0091); null until they say. */
  uploadMbps: number | null;
  /** Streams at once it allows. */
  streamLimit: number;
  /** Too little upload for a stream beside voice. */
  uploadTight: boolean;
  /** The ceilings of stream bitrate, a row a quality (ADR-0122). */
  ceilings: CeilingRow[];
  /** What one stream costs the server under them, Mbit/s. */
  streamMbps: number;
}

/** One quality's ceiling of stream bitrate and what the owner may pick, from `oc_proto`. */
export interface CeilingRow {
  height: number;
  fps: number;
  mbps: number;
  defaultMbps: number;
  choices: number[];
}

/** "1440p · 60 fps". */
export function qualityName(row: CeilingRow): string {
  return `${row.height}p · ${row.fps} fps`;
}

/** A row's list: "35 Мбит/с · по умолчанию" for the default. */
export function ceilingEntries(row: CeilingRow): { value: string; label: string }[] {
  return row.choices.map((mbps) => {
    const label = tr(`${mbps} Мбит/с`, `${mbps} Mbit/s`);
    return {
      value: String(mbps),
      label: mbps === row.defaultMbps ? tr(`${label} · по умолчанию`, `${label} · default`) : label,
    };
  });
}

/** What the ceilings cost, under the table (ADR-0122). */
export function ceilingCostText(load: Load): string {
  return tr(
    `Стрим стоит серверу ${load.streamMbps} Мбит/с: самое тяжёлое качество двум зрителям и звук. Выше потолок — чётче картинка, но меньше стримов сразу.`,
    `A stream costs the server ${load.streamMbps} Mbit/s: the heaviest quality to two viewers, and its sound. A higher ceiling means a sharper picture, but fewer streams at once.`,
  );
}

/** `Ceilings::stream_mbps` for the browser demo alone. */
export function demoStreamMbps(rows: readonly CeilingRow[]): number {
  const heaviest = Math.max(...rows.map((r) => r.mbps));
  return Math.ceil((heaviest * 18) / 10) + 2;
}

/** Upload speeds offered, Mbit/s: the same as `oc_proto::UPLOAD_CHOICES` (ADR-0091). */
export const UPLOAD_CHOICES = [10, 20, 50, 100, 200, 300, 500, 1000] as const;

/** The list of speeds; "unset" for not given. */
export function uploadEntries(): { value: string; label: string }[] {
  return [
    { value: "unset", label: tr("Не указано", "Not set") },
    ...UPLOAD_CHOICES.map((mbps) => ({ value: String(mbps), label: tr(`${mbps} Мбит/с`, `${mbps} Mbit/s`) })),
  ];
}

/**
 * `oc_proto::stream_limit` for the browser demo alone: the window shows the camp's own
 * figure. Kept equal by the same table in both tests.
 */
export function demoStreamLimit(uploadMbps: number | null, streamMbps = 65): number {
  if (uploadMbps === null) return 2;
  const budget = Math.floor(uploadMbps / 5) * 4;
  return Math.min(10, Math.max(1, Math.floor(Math.max(0, budget - 8) / streamMbps)));
}

/** What the chosen speed allows, under the list (ADR-0091). */
export function streamLimitText(load: Load): string {
  const n = load.streamLimit;
  const word = words(n, ["стрима", "стримов", "стримов"], ["stream", "streams"]);
  const streams = tr(`до ${n} ${word} сразу`, `up to ${n} ${word} at once`);
  if (load.uploadMbps === null) {
    return tr(
      `Сейчас ${streams}. Укажите скорость отдачи — предел станет по вашему интернету.`,
      `Now ${streams}. Set your upload speed to fit the limit to your internet.`,
    );
  }
  const mbps = load.uploadMbps;
  return tr(
    `${mbps} Мбит/с: ${streams}, голосу оставлено 8 Мбит/с. Кто начнёт стрим сверх предела, увидит причину.`,
    `${mbps} Mbit/s: ${streams}, 8 Mbit/s kept for voice. Anyone who goes live past the limit is told why.`,
  );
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
      return tr("Сервер запускается…", "Server is starting…");
    case "failed":
      return tr("Сервер не запустился", "Server failed to start");
    case "running":
      return tr("Сервер работает", "Server is running");
  }
}

/** "3 в лагере · 1 у костра" — or a hint while nobody came yet. */
export function crowd(members: readonly Member[]): string {
  if (members.length === 0) return tr("Пока никого — отправьте друзьям ссылку", "Nobody yet — send your friends the link");
  const seated = members.filter((m) => m.campfire !== null).length;
  const n = members.length;
  const word = words(n, ["человек", "человека", "человек"], ["person", "people"]);
  const people = tr(`${n} ${word} на сервере`, `${n} ${word} on the server`);
  return seated === 0 ? people : tr(`${people} · ${seated} в голосе`, `${people} · ${seated} in voice`);
}

/** Voice status for the footer. */
export function voice(status: ServerStatus): string {
  if (status.phase.kind !== "running") return tr("Голос: —", "Voice: —");
  const pid = status.livekitPid;
  return pid === null
    ? tr("Голос: перезапускается…", "Voice: restarting…")
    : tr(`Голос: работает (LiveKit, pid ${pid})`, `Voice: running (LiveKit, pid ${pid})`);
}

/** "640 кбит/с", "1,2 Мбит/с" / "640 kbit/s", "1.2 Mbit/s". */
export function rate(kbps: number): string {
  if (kbps < 1000) return tr(`${kbps} кбит/с`, `${kbps} kbit/s`);
  const mbps = (kbps / 1000).toFixed(1);
  return tr(`${mbps.replace(".", ",")} Мбит/с`, `${mbps} Mbit/s`);
}

/** The load line under the headline (ADR-0090), or null when there is nothing to say. */
export function loadLine(load: Load | null): string | null {
  if (load === null) return null;
  const parts: string[] = [];
  if (load.sentKbps !== null) {
    parts.push(tr(`Отдаёт ${rate(load.sentKbps)}`, `Sending ${rate(load.sentKbps)}`));
    if (load.receivedKbps !== null) parts.push(tr(`принимает ${rate(load.receivedKbps)}`, `receiving ${rate(load.receivedKbps)}`));
  }
  if (load.streams > 0) parts.push(`${load.streams} ${words(load.streams, ["стрим", "стрима", "стримов"], ["stream", "streams"])}`);
  return parts.length === 0 ? null : parts.join(" · ");
}

/** Russian plural: 1 человек, 2 человека, 5 человек. Russian only, whatever the language: bilingual texts use the i18n `plural`. */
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
  if (length === 0) return tr("Введите название", "Enter a name");
  if (length > max) return tr(`Не длиннее ${max} символов`, `No longer than ${max} characters`);
  return null;
}

/** A role as the window names it. */
export function roleLabel(role: Role): string {
  switch (role) {
    case "admin":
      return tr("Админ", "Admin");
    case "moderator":
      return tr("Модератор", "Moderator");
    case "member":
      return tr("Участник", "Member");
  }
}
