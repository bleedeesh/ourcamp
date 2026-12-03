// Builds the macOS client (ADR-0124): one app for Apple silicon and Intel, a .dmg for people
// and the same app packed with tar for updates, in target/pack/. Voice only: streams on macOS
// wait for a Mac to check them on (ADR-0056). No latest.json: it is signed apart, by
// `dev/sign-release.ts` (ADR-0084).
//
// Run on a Mac with both Rust targets: `rustup target add aarch64-apple-darwin x86_64-apple-darwin`,
// then `pnpm installers:macos`. The app is signed ad hoc only ("-" in tauri.conf.json): a Mac
// opens it after "Open Anyway" in System Settings, until there is an Apple Developer ID.

import { createHash } from "node:crypto";
import { execFileSync, execSync } from "node:child_process";
import { copyFileSync, existsSync, mkdirSync, readFileSync, readdirSync, rmSync } from "node:fs";
import { join } from "node:path";

import { macosNames } from "./sign-release.ts";

const root = join(import.meta.dirname, "..");
const TARGET = "universal-apple-darwin";

function main(): void {
  if (process.platform !== "darwin") throw new Error("the macOS app is built on macOS");
  const conf = JSON.parse(readFileSync(join(root, "apps", "desktop", "src-tauri", "tauri.conf.json"), "utf8")) as {
    version: string;
    productName: string;
  };
  const { version, productName } = conf;

  execSync(`pnpm --filter @ourcamp/desktop tauri build --target ${TARGET} --bundles app,dmg`, {
    cwd: root,
    stdio: "inherit",
  });

  const bundle = join(root, "target", TARGET, "release", "bundle");
  const app = `${productName}.app`;
  if (!existsSync(join(bundle, "macos", app))) throw new Error(`no ${app} in ${join(bundle, "macos")}`);
  // Tauri names it `OurCamp_<version>_universal.dmg`; an older version's may lie beside it.
  const dmgs = readdirSync(join(bundle, "dmg")).filter((f) => f.endsWith(".dmg") && f.includes(`_${version}_`));
  if (dmgs.length !== 1) throw new Error(`expected one .dmg of ${version}, found: ${dmgs.join(", ") || "none"}`);

  const pack = join(root, "target", "pack");
  mkdirSync(pack, { recursive: true });
  // A list from an earlier run must not go out beside these files.
  rmSync(join(pack, "latest.json"), { force: true });
  const names = macosNames(version);
  copyFileSync(join(bundle, "dmg", dmgs[0]!), join(pack, names.dmg));
  // The app at the top of the archive, as `crates/oc-update/src/macos.rs` expects it. Without
  // COPYFILE_DISABLE, macOS's tar adds `._` files with extended attributes beside every file.
  execFileSync("tar", ["-czf", join(pack, names.update), "-C", join(bundle, "macos"), app], {
    env: { ...process.env, COPYFILE_DISABLE: "1" },
    stdio: "inherit",
  });

  for (const file of [names.dmg, names.update]) {
    const bytes = readFileSync(join(pack, file));
    console.log(`${join(pack, file)}\n  sha256 ${createHash("sha256").update(bytes).digest("hex")}`);
  }
  console.log("latest.json is signed apart: node dev/sign-release.ts target/pack <version> (ADR-0084)");
}

main();
