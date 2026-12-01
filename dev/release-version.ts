// The version of a release, kept in one step everywhere it is written (ADR-0083):
//
//   pnpm release:version set 0.2.0   — writes it into every file below
//   pnpm release:version check v0.2.0 — fails unless every file says the tag's version (CI)
//
// After `set`, a `cargo build` brings Cargo.lock along; commit both.

import { readFileSync, writeFileSync } from "node:fs";
import { join, resolve } from "node:path";

/** Every place a release's version is written, and how to find it there. */
export const VERSION_FILES: { file: string; pattern: RegExp }[] = [
  { file: "apps/desktop/src-tauri/tauri.conf.json", pattern: /^(  "version": ")([^"]+)(")/m },
  { file: "apps/server/src-tauri/tauri.conf.json", pattern: /^(  "version": ")([^"]+)(")/m },
  { file: "apps/desktop/src-tauri/Cargo.toml", pattern: /^(version = ")([^"]+)(")/m },
  { file: "apps/server/src-tauri/Cargo.toml", pattern: /^(version = ")([^"]+)(")/m },
  { file: "crates/oc-server/Cargo.toml", pattern: /^(version = ")([^"]+)(")/m },
  { file: "apps/desktop/package.json", pattern: /^(  "version": ")([^"]+)(")/m },
  { file: "apps/server/package.json", pattern: /^(  "version": ")([^"]+)(")/m },
];

const PLAIN = /^\d+\.\d+\.\d+$/;

/** `v0.2.0` or `0.2.0` → `0.2.0`; anything else throws. */
export function versionOf(tagOrVersion: string): string {
  const version = tagOrVersion.replace(/^v/, "");
  if (!PLAIN.test(version)) throw new Error(`"${tagOrVersion}" is not v<major>.<minor>.<patch>`);
  return version;
}

/** What each file says. */
export function readVersions(read: (file: string) => string): Map<string, string> {
  const found = new Map<string, string>();
  for (const { file, pattern } of VERSION_FILES) {
    const match = pattern.exec(read(file));
    if (!match) throw new Error(`no version in ${file}`);
    found.set(file, match[2]);
  }
  return found;
}

/** The files that do not say `version`, with what they say instead. */
export function mismatches(versions: Map<string, string>, version: string): string[] {
  return [...versions].filter(([, v]) => v !== version).map(([file, v]) => `${file}: ${v}`);
}

/** `text` with its version replaced. */
export function withVersion(text: string, pattern: RegExp, version: string): string {
  return text.replace(pattern, (_, before: string, _old: string, after: string) => `${before}${version}${after}`);
}

function main(): void {
  const root = join(import.meta.dirname, "..");
  const read = (file: string) => readFileSync(join(root, file), "utf8");
  const [command, argument] = process.argv.slice(2);
  if (!argument || (command !== "set" && command !== "check")) {
    throw new Error("usage: pnpm release:version set 0.2.0 | check v0.2.0");
  }
  const version = versionOf(argument);
  if (command === "set") {
    for (const { file, pattern } of VERSION_FILES) {
      writeFileSync(join(root, file), withVersion(read(file), pattern, version));
    }
    console.log(`${version} in ${VERSION_FILES.length} files; build once so Cargo.lock follows, then commit`);
    return;
  }
  const wrong = mismatches(readVersions(read), version);
  if (wrong.length > 0) throw new Error(`the tag says ${version}, but:\n  ${wrong.join("\n  ")}`);
  console.log(`every file says ${version}`);
}

// Run, not imported by the tests (`import.meta.main` is newer than the Node of CI).
if (process.argv[1] && resolve(process.argv[1]) === import.meta.filename) main();
