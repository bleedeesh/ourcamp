import { invoke } from "@tauri-apps/api/core";
import { tr } from "@ourcamp/ui/i18n.ts";
import { subscribe } from "@ourcamp/ui/tauri-events.ts";

import type { AddressChoice, Reach } from "./address.ts";
import {
  demoStreamLimit,
  demoStreamMbps,
  STARTING,
  type CeilingRow,
  type Channel,
  type Role,
  type ServerStatus,
} from "./status.ts";

/** The camp's table for the demo: `oc_proto`'s defaults and choices. */
const DEMO_CEILINGS: CeilingRow[] = [
  { height: 720, fps: 30, mbps: 6, defaultMbps: 6, choices: [3, 4, 6, 9, 12] },
  { height: 720, fps: 60, mbps: 10, defaultMbps: 10, choices: [5, 8, 10, 15, 20] },
  { height: 1080, fps: 30, mbps: 12, defaultMbps: 12, choices: [6, 9, 12, 18, 25] },
  { height: 1080, fps: 60, mbps: 25, defaultMbps: 25, choices: [12, 18, 25, 35, 50] },
  { height: 1440, fps: 30, mbps: 20, defaultMbps: 20, choices: [10, 15, 20, 30, 40] },
  { height: 1440, fps: 60, mbps: 35, defaultMbps: 35, choices: [20, 25, 35, 50, 70] },
];

/**
 * What the window asks of the camp (src-tauri/src/lib.rs, manage.rs). Changes resolve
 * when saved — the window sees them through `onStatus` like everyone else — and reject
 * with a sentence ready to show.
 */
export interface ServerApi {
  status(): Promise<ServerStatus>;
  onStatus(listener: (status: ServerStatus) => void): () => void;
  retry(): Promise<void>;
  /** Keeps a friends address and restarts the camp with it (ADR-0037). */
  setAddress(choice: AddressChoice): Promise<void>;
  /** Looks for networks again (a VPN switched on after the start). */
  refreshAddresses(): Promise<void>;
  renameCamp(name: string): Promise<void>;
  /** Opens the camp to anyone with its address, or back to invites only (ADR-0040). */
  setOpen(open: boolean): Promise<void>;
  /** Upload given to the server, Mbit/s; null forgets it (ADR-0091). */
  setUpload(mbps: number | null): Promise<void>;
  /** A quality's ceiling of stream bitrate, Mbit/s; null goes back to the default (ADR-0122). */
  setCeiling(height: number, fps: number, mbps: number | null): Promise<void>;
  setRole(userId: string, role: Role): Promise<void>;
  createChannel(name: string, kind: Channel["kind"]): Promise<void>;
  renameChannel(id: string, name: string): Promise<void>;
  deleteChannel(id: string): Promise<void>;
  /** Closes a campfire or opens it (ADR-0098). */
  setChannelClosed(id: string, closed: boolean): Promise<void>;
  /** Out of the camp, no ban: the friends link brings them back (ADR-0028). */
  kick(userId: string): Promise<void>;
  /** Someone in voice to another campfire. */
  moveMember(userId: string, channelId: string): Promise<void>;
  setSilenced(userId: string, silenced: boolean): Promise<void>;
  /** A member's avatar as a picture for <img> (ADR-0035); null without one. */
  avatar(userId: string): Promise<Blob | null>;
}

/** base64url → bytes (as `oc_proto::encode_bytes` writes them). */
function decodeBase64Url(text: string): Uint8Array<ArrayBuffer> {
  const binary = atob(text.replace(/-/g, "+").replace(/_/g, "/"));
  return Uint8Array.from(binary, (c) => c.charCodeAt(0));
}

export function isTauri(): boolean {
  return "__TAURI_INTERNALS__" in window;
}

export class TauriServerApi implements ServerApi {
  status(): Promise<ServerStatus> {
    return invoke<ServerStatus>("server_status");
  }

  onStatus(listener: (status: ServerStatus) => void): () => void {
    return subscribe<ServerStatus>("server://status", listener);
  }

  retry(): Promise<void> {
    return invoke("server_retry");
  }

  setAddress(choice: AddressChoice): Promise<void> {
    return invoke("server_set_address", { choice });
  }

  refreshAddresses(): Promise<void> {
    return invoke("server_refresh_addresses");
  }

  renameCamp(name: string): Promise<void> {
    return invoke("server_rename_camp", { name });
  }

  setOpen(open: boolean): Promise<void> {
    return invoke("server_set_open", { open });
  }

  setUpload(mbps: number | null): Promise<void> {
    return invoke("server_set_upload", { mbps });
  }

  setCeiling(height: number, fps: number, mbps: number | null): Promise<void> {
    return invoke("server_set_ceiling", { height, fps, mbps });
  }

  setRole(userId: string, role: Role): Promise<void> {
    return invoke("server_set_role", { userId, role });
  }

  createChannel(name: string, kind: Channel["kind"]): Promise<void> {
    return invoke("server_create_channel", { name, kind });
  }

  renameChannel(id: string, name: string): Promise<void> {
    return invoke("server_rename_channel", { id, name });
  }

  deleteChannel(id: string): Promise<void> {
    return invoke("server_delete_channel", { id });
  }

  setChannelClosed(id: string, closed: boolean): Promise<void> {
    return invoke("server_set_channel_closed", { id, closed });
  }

  kick(userId: string): Promise<void> {
    return invoke("server_kick", { userId });
  }

  moveMember(userId: string, channelId: string): Promise<void> {
    return invoke("server_move_member", { userId, channelId });
  }

  setSilenced(userId: string, silenced: boolean): Promise<void> {
    return invoke("server_set_silenced", { userId, silenced });
  }

  async avatar(userId: string): Promise<Blob | null> {
    const avatar = await invoke<{ mime: string; data: string } | null>("server_avatar", { userId });
    return avatar === null ? null : new Blob([decodeBase64Url(avatar.data)], { type: avatar.mime });
  }
}

const LAN = { kind: "lan", ip: "192.168.1.2", grey: false } as const;
const RADMIN = { kind: "radmin", ip: "26.12.34.56", grey: false } as const;
const ROUTER = { kind: "router", ip: "85.143.20.11", grey: false } as const;
const ROUTER_CHOSEN = { kind: "detected", which: "router" } as const;
const FP = "_Sr2o8XYvU2szmjofpL8y3VsZdOgO-e0cqwXOJZqBP8";

/**
 * Address situations for laying out «Адрес для друзей» (ADR-0037) in the browser:
 * `?demo=<name>`. Each is the reach the real window would have, and the host its link
 * would carry.
 */
export const DEMO_ADDRESSES: Record<string, { reach: Reach; host: string }> = {
  // Radmin installed and on; the owner has not picked anything.
  radmin: { reach: { choice: { kind: "auto" }, options: [LAN, RADMIN], note: null, ports: null }, host: LAN.ip },
  // Radmin picked: the link goes through the tunnel.
  "radmin-chosen": {
    reach: { choice: { kind: "detected", which: "radmin" }, options: [LAN, RADMIN], note: null, ports: null },
    host: RADMIN.ip,
  },
  // Radmin picked, then switched off: the main network meanwhile, and it is said.
  "radmin-off": {
    reach: {
      choice: { kind: "detected", which: "radmin" },
      options: [LAN],
      note: "Radmin VPN сейчас не найден — ссылка ведёт по основной сети. Включите его и выберите снова",
      ports: null,
    },
    host: LAN.ip,
  },
  // No VPN at all: a home network only.
  lan: { reach: { choice: { kind: "auto" }, options: [LAN], note: null, ports: null }, host: LAN.ip },
  // The internet through the router: ports opened over UPnP, the port answers.
  router: {
    reach: { choice: ROUTER_CHOSEN, options: [LAN, ROUTER], note: null, ports: { state: "open", externalIp: ROUTER.ip, answers: true } },
    host: ROUTER.ip,
  },
  // Opened, but the router does not loop back: only a friend can tell.
  "router-noloop": {
    reach: { choice: ROUTER_CHOSEN, options: [LAN, ROUTER], note: null, ports: { state: "open", externalIp: ROUTER.ip, answers: null } },
    host: ROUTER.ip,
  },
  // The router refused a port.
  "router-failed": {
    reach: {
      choice: ROUTER_CHOSEN,
      options: [LAN, ROUTER],
      note: null,
      ports: { state: "failed", message: "порт 7780 на роутере уже занят другим устройством" },
    },
    host: ROUTER.ip,
  },
  // The provider's "grey" address (CGNAT): no way in from the internet at all.
  "router-grey": {
    reach: {
      choice: ROUTER_CHOSEN,
      options: [LAN, RADMIN, { kind: "router", ip: "100.91.68.10", grey: true }],
      note: "Провайдер даёт «серый» адрес (CGNAT): из интернета к этому ПК не подключиться, даже с открытыми портами. Друзей можно позвать через Radmin VPN, или сервер — на хостинг",
      ports: null,
    },
    host: LAN.ip,
  },
  // Every VPN this window knows about.
  "all-vpns": {
    reach: {
      choice: { kind: "auto" },
      options: [LAN, RADMIN, { kind: "hamachi", ip: "25.40.11.7", grey: false }, { kind: "tailscale", ip: "100.101.2.3", grey: false }],
      note: null,
      ports: null,
    },
    host: LAN.ip,
  },
  // A DDNS name or a static IP typed by the owner.
  custom: {
    reach: { choice: { kind: "custom", host: "mycamp.duckdns.org" }, options: [LAN, RADMIN], note: null, ports: null },
    host: "mycamp.duckdns.org",
  },
  // A hosting server: the public address is on the network card.
  hosting: { reach: { choice: { kind: "auto" }, options: [{ kind: "public", ip: "85.143.20.11", grey: false }], note: null, ports: null }, host: "85.143.20.11" },
};

/** Browser-only stand-in (`pnpm --filter @ourcamp/server dev`): a camp held in memory. */
export class DemoServerApi implements ServerApi {
  /** `scenario`: one of {@link DEMO_ADDRESSES} (`?demo=`); Radmin on by default. `open`: an open camp (`&open`). */
  constructor(scenario: string | null = null, open = false) {
    const { reach, host } = DEMO_ADDRESSES[scenario ?? "radmin"] ?? DEMO_ADDRESSES.radmin!;
    this.#status = {
      ...this.#status,
      reach,
      open,
      address: `${host}:7780`,
      joinLink: `ourcamp://${host}/join/k3j4h5g6f7d8s9a0?fp=${FP}`,
      openLink: `ourcamp://${host}?fp=${FP}`,
    };
  }

  #status: ServerStatus = {
    ...STARTING,
    phase: { kind: "running" },
    campName: "Мой сервер",
    channels: [
      { id: "c0", name: "Voice", kind: "voice", afk: false, closed: false },
      { id: "c1", name: "Chat", kind: "text", afk: false, closed: false },
      { id: "afk", name: "AFK", kind: "voice", afk: true, closed: false },
    ],
    address: "192.168.1.2:7780",
    fingerprint: "_Sr2o8XYvU2szmjofpL8y3VsZdOgO-e0cqwXOJZqBP8",
    joinLink: "ourcamp://192.168.1.2/join/k3j4h5g6f7d8s9a0?fp=_Sr2o8XYvU2szmjofpL8y3VsZdOgO-e0cqwXOJZqBP8",
    members: [
      { userId: "u1", name: "bleedeesh", role: "admin", campfire: "Voice", campfireId: "c0", micMuted: false, silenced: false, avatar: null },
      { userId: "u2", name: "angelina", role: "moderator", campfire: "Voice", campfireId: "c0", micMuted: true, silenced: false, avatar: null },
      { userId: "u3", name: "Артём", role: "member", campfire: null, campfireId: null, micMuted: false, silenced: true, avatar: null },
    ],
    livekitPid: 18244,
    load: {
      streams: 1,
      sentKbps: 1240,
      receivedKbps: 310,
      uploadMbps: null,
      streamLimit: 2,
      uploadTight: false,
      ceilings: DEMO_CEILINGS,
      streamMbps: 65,
    },
    reach: {
      choice: { kind: "auto" },
      options: [LAN, RADMIN],
      note: null,
      ports: null,
    },
  };
  readonly #listeners = new Set<(status: ServerStatus) => void>();
  #nextId = 1;

  status(): Promise<ServerStatus> {
    return Promise.resolve(this.#status);
  }

  onStatus(listener: (status: ServerStatus) => void): () => void {
    this.#listeners.add(listener);
    return () => this.#listeners.delete(listener);
  }

  retry(): Promise<void> {
    return Promise.resolve();
  }

  setAddress(choice: AddressChoice): Promise<void> {
    if (choice.kind === "custom" && !/^[a-z0-9.-]+$/i.test(choice.host.trim())) {
      return Promise.reject(new Error(tr("Введите домен (mycamp.duckdns.org) или IP (85.12.34.56)", "Enter a domain (mycamp.duckdns.org) or an IP (85.12.34.56)")));
    }
    const host =
      choice.kind === "custom"
        ? choice.host.trim().toLowerCase()
        : (this.#status.reach.options.find((o) => choice.kind === "detected" && o.kind === choice.which) ??
            this.#status.reach.options[0])?.ip ?? "127.0.0.1";
    return this.#change({
      ...this.#status,
      address: `${host}:7780`,
      joinLink: `ourcamp://${host}/join/k3j4h5g6f7d8s9a0?fp=_Sr2o8XYvU2szmjofpL8y3VsZdOgO-e0cqwXOJZqBP8`,
      openLink: `ourcamp://${host}?fp=_Sr2o8XYvU2szmjofpL8y3VsZdOgO-e0cqwXOJZqBP8`,
      reach: { ...this.#status.reach, choice, note: null, ports: null },
    });
  }

  refreshAddresses(): Promise<void> {
    return Promise.resolve();
  }

  renameCamp(name: string): Promise<void> {
    return this.#change({ ...this.#status, campName: name.trim() });
  }

  setOpen(open: boolean): Promise<void> {
    return this.#change({ ...this.#status, open });
  }

  setUpload(mbps: number | null): Promise<void> {
    const load = this.#status.load;
    if (load === null) return Promise.resolve();
    const streamLimit = demoStreamLimit(mbps, load.streamMbps);
    const uploadTight = mbps !== null && Math.floor(mbps / 5) * 4 < 8 + load.streamMbps;
    return this.#change({ ...this.#status, load: { ...load, uploadMbps: mbps, streamLimit, uploadTight } });
  }

  setCeiling(height: number, fps: number, mbps: number | null): Promise<void> {
    const load = this.#status.load;
    if (load === null) return Promise.resolve();
    const ceilings = load.ceilings.map((row) =>
      row.height === height && row.fps === fps ? { ...row, mbps: mbps ?? row.defaultMbps } : row,
    );
    const streamMbps = demoStreamMbps(ceilings);
    const streamLimit = demoStreamLimit(load.uploadMbps, streamMbps);
    const uploadTight = load.uploadMbps !== null && Math.floor(load.uploadMbps / 5) * 4 < 8 + streamMbps;
    return this.#change({ ...this.#status, load: { ...load, ceilings, streamMbps, streamLimit, uploadTight } });
  }

  setRole(userId: string, role: Role): Promise<void> {
    const members = this.#status.members.map((m) => (m.userId === userId ? { ...m, role } : m));
    return this.#change({ ...this.#status, members });
  }

  createChannel(name: string, kind: Channel["kind"]): Promise<void> {
    const channels = [...this.#status.channels];
    const afk = channels.findIndex((c) => c.afk);
    channels.splice(afk === -1 ? channels.length : afk, 0, { id: `demo${this.#nextId++}`, name: name.trim(), kind, afk: false, closed: false });
    return this.#change({ ...this.#status, channels });
  }

  renameChannel(id: string, name: string): Promise<void> {
    const channels = this.#status.channels.map((c) => (c.id === id ? { ...c, name: name.trim() } : c));
    return this.#change({ ...this.#status, channels });
  }

  deleteChannel(id: string): Promise<void> {
    if (this.#status.channels.find((c) => c.id === id)?.afk) {
      return Promise.reject(new Error(tr("Канал AFK удалить нельзя — его можно только переименовать", "The AFK channel can’t be deleted — only renamed")));
    }
    return this.#change({ ...this.#status, channels: this.#status.channels.filter((c) => c.id !== id) });
  }

  setChannelClosed(id: string, closed: boolean): Promise<void> {
    const channels = this.#status.channels.map((c) => (c.id === id ? { ...c, closed } : c));
    return this.#change({ ...this.#status, channels });
  }

  kick(userId: string): Promise<void> {
    return this.#change({ ...this.#status, members: this.#status.members.filter((m) => m.userId !== userId) });
  }

  moveMember(userId: string, channelId: string): Promise<void> {
    const channel = this.#status.channels.find((c) => c.id === channelId);
    if (channel?.kind !== "voice") return Promise.reject(new Error(tr("Перенести можно только в голосовой канал", "Members can only be moved to a voice channel")));
    const members = this.#status.members.map((m) =>
      m.userId === userId ? { ...m, campfire: channel.name, campfireId: channel.id } : m,
    );
    return this.#change({ ...this.#status, members });
  }

  setSilenced(userId: string, silenced: boolean): Promise<void> {
    const members = this.#status.members.map((m) => (m.userId === userId ? { ...m, silenced } : m));
    return this.#change({ ...this.#status, members });
  }

  avatar(): Promise<Blob | null> {
    // The demo's people have no pictures.
    return Promise.resolve(null);
  }

  #change(status: ServerStatus): Promise<void> {
    this.#status = status;
    for (const l of this.#listeners) l(status);
    return Promise.resolve();
  }
}
