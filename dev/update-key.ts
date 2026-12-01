// Makes the key that signs updates (ADR-0082): `pnpm update-key <where to keep the private key>`.
//
// The private key is written only outside the project, to the path given, and never shown. The
// public one goes into crates/oc-update/update-key.pub, to be committed: the apps build it in.
//
// Once installed copies carry a key, losing its private half means they can never be updated
// again; replacing it means the same for them. So an existing key is not replaced.

import { generateKeyPairSync } from "node:crypto";
import { existsSync, readFileSync, writeFileSync } from "node:fs";
import { dirname, isAbsolute, join, relative, resolve } from "node:path";

import { publicKeyHex } from "./update-manifest.ts";

const root = join(import.meta.dirname, "..");
const publicPath = join(root, "crates", "oc-update", "update-key.pub");

function main(): void {
  const target = process.argv[2];
  if (!target) throw new Error("usage: pnpm update-key <path outside the project for the private key>");
  const privatePath = resolve(target);
  // Another drive gives an absolute path back.
  const fromRoot = relative(root, privatePath);
  if (!fromRoot.startsWith("..") && !isAbsolute(fromRoot)) {
    throw new Error("the private key must not be inside the project: it would be one `git add` from GitHub");
  }
  if (!existsSync(dirname(privatePath))) throw new Error(`no folder ${dirname(privatePath)}: create it or pick another`);
  if (existsSync(privatePath)) throw new Error(`${privatePath} exists: not overwritten`);
  if (readFileSync(publicPath, "utf8").trim() !== "") {
    throw new Error("update-key.pub already has a key: installed copies trust it, it is not replaced");
  }

  const { privateKey } = generateKeyPairSync("ed25519");
  // `wx`: fails rather than replaces, should the file appear in between.
  writeFileSync(privatePath, privateKey.export({ format: "pem", type: "pkcs8" }), { flag: "wx", mode: 0o600 });
  writeFileSync(publicPath, `${publicKeyHex(privateKey)}\n`);
  console.log(`private key: ${privatePath}  (keep it and a copy; its text is the secret OC_UPDATE_KEY of the environment "release", ADR-0084)`);
  console.log(`public key:  ${publicPath}  (commit it)`);
}

main();
