// Signs a release's installers into latest.json (ADR-0082, ADR-0084):
//
//   OC_UPDATE_KEY=<private key> node dev/sign-release.ts <folder with the installers> <version>
//
// Kept apart from the build on purpose: it needs Node and nothing else, no `pnpm install`, no
// crate's build script, so the private key never shares a process tree with code from
// npm or crates.io. CI runs it in a job of its own; by hand it is the fallback, never part of a build.
// `OC_UPDATE_NOTES_FILE`: what is new, for the windows.

import { createPrivateKey, createPublicKey, verify } from "node:crypto";
import { readFileSync, readdirSync, writeFileSync } from "node:fs";
import { join, resolve } from "node:path";

import { makeManifest, publicKeyHex, signedMessage, type App, type Installer } from "./update-manifest.ts";

const root = join(import.meta.dirname, "..");

/**
 * What a release calls the installer Tauri built (ADR-0085): the system in the name, no spaces
 * (GitHub would turn them into dots). `null` for anything else, an older version's included.
 */
export function releaseName(built: string, version: string): string | null {
  if (built === `OurCamp_${version}_x64-setup.exe`) return `OurCamp-${version}-windows-x64.exe`;
  if (built === `OurCamp Server_${version}_x64-setup.exe`) return `OurCamp-Server-${version}-windows-x64.exe`;
  return null;
}

/**
 * The macOS client's files, named by `dev/pack-macos.ts` (ADR-0124): one build for Apple silicon
 * and Intel. People download the `.dmg`; the app updates itself from the `.app.tar.gz`.
 */
export function macosNames(version: string): { dmg: string; update: string } {
  return { dmg: `OurCamp-${version}-macos.dmg`, update: `OurCamp-${version}-macos.app.tar.gz` };
}

/** Which package of the list a release file is (`releaseName`, `macosNames`); `null` if none. */
export function appOf(file: string, version: string): App | null {
  if (file === `OurCamp-${version}-windows-x64.exe`) return "desktop";
  if (file === `OurCamp-Server-${version}-windows-x64.exe`) return "server";
  if (file === macosNames(version).update) return "desktop-macos";
  return null;
}

/** Every release carries all of them: a system left out would find no update and say so. */
export const PACKAGES: readonly App[] = ["desktop", "desktop-macos", "server"];

/** Writes `<folder>/latest.json` for `version` and checks it back; `builtIn` is the apps' public key. */
export function signRelease(
  folder: string,
  version: string,
  keyPath: string,
  notes: string,
  builtIn: string = readFileSync(join(root, "crates", "oc-update", "update-key.pub"), "utf8").trim(),
): void {
  const installers: Installer[] = readdirSync(folder).flatMap((file) => {
    const app = appOf(file, version);
    return app ? [{ app, file, bytes: readFileSync(join(folder, file)) }] : [];
  });
  const apps = installers.map((i) => i.app).sort();
  if (apps.join() !== PACKAGES.join()) {
    throw new Error(`expected ${PACKAGES.join(", ")} of ${version} in ${folder}, found: ${apps.join() || "none"}`);
  }
  const privateKey = createPrivateKey(readFileSync(keyPath));
  if (publicKeyHex(privateKey) !== builtIn) throw new Error("OC_UPDATE_KEY is not the key in update-key.pub");
  const manifest = makeManifest(version, notes, installers, privateKey);

  // As the apps will: a signature that does not hold here would hold nowhere.
  const publicKey = createPublicKey(privateKey);
  for (const app of PACKAGES) {
    const p = manifest.apps[app]!;
    const message = Buffer.from(signedMessage(app, version, p.size, p.sha256));
    if (!verify(null, message, publicKey, Buffer.from(p.signature, "hex"))) throw new Error(`${app}: signature does not hold`);
  }
  writeFileSync(join(folder, "latest.json"), `${JSON.stringify(manifest, null, 2)}\n`);
  console.log(`${join(folder, "latest.json")}: signed for ${version}`);
}

function main(): void {
  const [folder, version] = process.argv.slice(2);
  const keyPath = process.env.OC_UPDATE_KEY;
  if (!folder || !version || !keyPath) {
    throw new Error("usage: OC_UPDATE_KEY=<key> node dev/sign-release.ts <folder> <version>");
  }
  const notesFile = process.env.OC_UPDATE_NOTES_FILE;
  const notes = notesFile ? readFileSync(notesFile, "utf8").trim() : "";
  signRelease(folder, version, keyPath, notes);
}

// Run, not imported (`import.meta.main` is newer than the Node of CI).
if (process.argv[1] && resolve(process.argv[1]) === import.meta.filename) main();
