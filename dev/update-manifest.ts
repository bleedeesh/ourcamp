// The signed list of a release, latest.json (ADR-0082): for each app where its installer is,
// its size and SHA-256, signed with Ed25519. `crates/oc-update` checks it with the public key
// built into the apps, and spells the signed message the same way (a test there holds a
// signature made here).

import { createHash, createPublicKey, sign, type KeyObject } from "node:crypto";

/**
 * A package of the list: `Platform::package` in `crates/oc-update`. Windows has the bare names it
 * had from the start; macOS's client is the app itself, packed with tar (ADR-0124).
 */
export type App = "desktop" | "server" | "desktop-macos";

export interface Installer {
  app: App;
  /** The name it has in the release. */
  file: string;
  bytes: Uint8Array;
}

export interface Package {
  url: string;
  size: number;
  sha256: string;
  signature: string;
}

export interface Manifest {
  version: string;
  notes: string;
  apps: Partial<Record<App, Package>>;
}

/** Where GitHub serves a file of the release tagged `v<version>`. */
export function releaseUrl(version: string, file: string): string {
  return `https://github.com/bleedeesh/ourcamp/releases/download/v${version}/${encodeURIComponent(file)}`;
}

/** What the key signs: the same text as `signed_message` in `crates/oc-update`. */
export function signedMessage(app: App, version: string, size: number, sha256: string): string {
  return `ourcamp-update/1\n${app}\n${version}\n${size}\n${sha256}\n`;
}

/** The raw 32 bytes of an Ed25519 public key, in hex: what `update-key.pub` holds. */
export function publicKeyHex(key: KeyObject): string {
  const publicKey = key.type === "private" ? createPublicKey(key) : key;
  const der = publicKey.export({ format: "der", type: "spki" });
  return Buffer.from(der.subarray(der.length - 32)).toString("hex");
}

export function makeManifest(
  version: string,
  notes: string,
  installers: Installer[],
  privateKey: KeyObject,
  urlOf: (file: string) => string = (file) => releaseUrl(version, file),
): Manifest {
  if (!/^\d+\.\d+\.\d+$/.test(version)) throw new Error(`version "${version}" is not major.minor.patch`);
  const apps: Manifest["apps"] = {};
  for (const { app, file, bytes } of installers) {
    const sha256 = createHash("sha256").update(bytes).digest("hex");
    const message = signedMessage(app, version, bytes.length, sha256);
    apps[app] = {
      url: urlOf(file),
      size: bytes.length,
      sha256,
      signature: sign(null, Buffer.from(message), privateKey).toString("hex"),
    };
  }
  return { version, notes, apps };
}
