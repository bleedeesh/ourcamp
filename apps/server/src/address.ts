// «Адрес для друзей» (ADR-0037): mirrors `src-tauri/src/address.rs`; the words the
// window says about each choice.

import { tr } from "@ourcamp/ui/i18n.ts";

export type AddressKind = "lan" | "public" | "radmin" | "hamachi" | "tailscale" | "router";

export type AddressChoice =
  | { kind: "auto" }
  | { kind: "detected"; which: AddressKind }
  | { kind: "custom"; host: string };

export interface AddressOption {
  kind: AddressKind;
  ip: string;
  /** The router's address is "grey" (CGNAT): no way in from the internet. */
  grey: boolean;
}

/** The camp's ports on the router (ADR-0039). */
export type Ports =
  | { state: "opening" }
  | { state: "open"; externalIp: string; answers: boolean | null }
  | { state: "failed"; message: string };

export interface Reach {
  choice: AddressChoice;
  /** Detected now: the main network first, then each VPN found. */
  options: AddressOption[];
  /** Why the link is not at the chosen address right now. */
  note: string | null;
  /** The ports on the router; null unless the internet address is chosen. */
  ports: Ports | null;
}

export const NO_REACH: Reach = { choice: { kind: "auto" }, options: [], note: null, ports: null };

/** An address kind's name in the list (`undefined` at run time for a kind this window does not know). */
export function kindTitle(kind: AddressKind): string {
  switch (kind) {
    case "lan":
      return tr("Локальная сеть", "Local network");
    case "public":
      return tr("Внешний адрес", "Public address");
    case "radmin":
      return "Radmin VPN";
    case "hamachi":
      return "Hamachi";
    case "tailscale":
      return "Tailscale";
    case "router":
      return tr("Интернет через роутер", "Internet via router");
  }
}

function ports(): string {
  return tr(
    "Порты 7780 и 7881 (TCP), 7780 и 7882 (UDP) должны быть открыты.",
    "Ports 7780 and 7881 (TCP), 7780 and 7882 (UDP) must be open.",
  );
}

/** What friends need for a kind of address. */
function needs(kind: AddressKind): string {
  switch (kind) {
    case "lan":
      return tr(
        "Зайдут только те, кто в той же сети: один роутер или Wi-Fi.",
        "Only people on the same network can join: one router or Wi-Fi.",
      );
    case "public":
      return tr(`Друзья заходят из интернета. ${ports()}`, `Friends join over the internet. ${ports()}`);
    case "radmin":
    case "hamachi":
    case "tailscale":
      return tr(
        `Друзья должны быть в той же сети ${kindTitle(kind)}. Порты открывать не нужно.`,
        `Friends need to be in the same ${kindTitle(kind)} network. No ports to open.`,
      );
    case "router":
      return tr(
        "Друзья заходят из интернета. Порты на роутере сервер откроет сам (UPnP) и закроет, когда остановится.",
        "Friends join over the internet. The server opens the router’s ports itself (UPnP) and closes them when it stops.",
      );
  }
}

/** The hint under the choice; `null` when a warning says it all (a grey router address). */
export function addressHint(reach: Reach): string | null {
  const { choice, options } = reach;
  switch (choice.kind) {
    case "auto":
      return needs(options[0]?.kind ?? "lan");
    case "detected":
      if (options.some((o) => o.kind === choice.which && o.grey)) return null;
      return needs(choice.which);
    case "custom":
      return tr(
        `Домен или IP, по которому вас видно из интернета: DDNS, статичный IP, хостинг. ${ports()}`,
        `A domain or IP you’re reachable at from the internet: DDNS, a static IP, hosting. ${ports()}`,
      );
  }
}

/** The line about the router's ports, and whether it is a warning. */
export function portsLine(ports: Ports | null): { text: string; warn: boolean } | null {
  switch (ports?.state) {
    case undefined:
      return null;
    case "opening":
      return { text: tr("Открываем порты на роутере…", "Opening ports on the router…"), warn: false };
    case "open":
      return ports.answers
        ? {
            text: tr(
              `Порты открыты на роутере, сервер отвечает по ${ports.externalIp}.`,
              `Ports are open on the router, the server answers at ${ports.externalIp}.`,
            ),
            warn: false,
          }
        : {
            text: tr(
              "Порты открыты на роутере. Изнутри сети это не проверить — роутер не возвращает подключения к себе. Попросите друга зайти по ссылке.",
              "Ports are open on the router. This can’t be checked from inside the network — the router doesn’t loop connections back. Ask a friend to join by the link.",
            ),
            warn: false,
          };
    case "failed":
      return {
        text: tr(
          `Не получилось открыть порты: ${ports.message}. Откройте 7780 и 7881 (TCP), 7780 и 7882 (UDP) в настройках роутера вручную.`,
          `Couldn’t open the ports: ${ports.message}. Open 7780 and 7881 (TCP), 7780 and 7882 (UDP) in the router’s settings yourself.`,
        ),
        warn: true,
      };
  }
}

/** A choice as a <select> value, and back. */
export function choiceValue(choice: AddressChoice): string {
  switch (choice.kind) {
    case "auto":
      return "auto";
    case "detected":
      return `detected:${choice.which}`;
    case "custom":
      return "custom";
  }
}

export function choiceFromValue(value: string, host: string): AddressChoice {
  if (value === "custom") return { kind: "custom", host };
  if (value.startsWith("detected:")) return { kind: "detected", which: value.slice("detected:".length) as AddressKind };
  return { kind: "auto" };
}

/** One entry of the list: the address's name, its IP muted on the right. */
export interface AddressEntry {
  value: string;
  label: string;
  detail?: string;
}

/** The list's entries: automatic, each detected network (and a kept one that is gone), custom. */
export function addressEntries(reach: Reach): AddressEntry[] {
  const [main] = reach.options;
  const auto = tr("Автоматически", "Automatic");
  const entries: AddressEntry[] = [main ? { value: "auto", label: auto, detail: main.ip } : { value: "auto", label: auto }];
  for (const o of reach.options) {
    entries.push({ value: `detected:${o.kind}`, label: kindTitle(o.kind), detail: o.grey ? tr(`${o.ip} · серый`, `${o.ip} · grey`) : o.ip });
  }
  const { choice } = reach;
  if (choice.kind === "detected" && !reach.options.some((o) => o.kind === choice.which)) {
    entries.push({ value: choiceValue(choice), label: kindTitle(choice.which) ?? choice.which, detail: tr("не найден", "not found") });
  }
  entries.push({ value: "custom", label: tr("Свой адрес: домен или IP", "Custom address: domain or IP") });
  return entries;
}
