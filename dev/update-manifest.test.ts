import assert from "node:assert/strict";
import { createHash, generateKeyPairSync, verify } from "node:crypto";
import { test } from "node:test";

import { makeManifest, publicKeyHex, releaseUrl, signedMessage } from "./update-manifest.ts";

test("each installer is signed with its app, version, size and hash", () => {
  const { privateKey, publicKey } = generateKeyPairSync("ed25519");
  const bytes = new TextEncoder().encode("MZ installer");
  const manifest = makeManifest("0.2.0", "Что нового", [{ app: "desktop", file: "OurCamp_0.2.0_x64-setup.exe", bytes }], privateKey);
  const desktop = manifest.apps.desktop!;
  assert.equal(desktop.size, bytes.length);
  assert.equal(desktop.sha256, createHash("sha256").update(bytes).digest("hex"));
  assert.equal(desktop.url, "https://github.com/bleedeesh/ourcamp/releases/download/v0.2.0/OurCamp_0.2.0_x64-setup.exe");
  const message = Buffer.from(signedMessage("desktop", "0.2.0", desktop.size, desktop.sha256));
  assert.ok(verify(null, message, publicKey, Buffer.from(desktop.signature, "hex")));
  const asServer = Buffer.from(signedMessage("server", "0.2.0", desktop.size, desktop.sha256));
  assert.ok(!verify(null, asServer, publicKey, Buffer.from(desktop.signature, "hex")));
  assert.equal(manifest.apps.server, undefined);
});

test("the public key is 32 bytes in hex, from either half", () => {
  const { privateKey, publicKey } = generateKeyPairSync("ed25519");
  assert.match(publicKeyHex(privateKey), /^[0-9a-f]{64}$/);
  assert.equal(publicKeyHex(privateKey), publicKeyHex(publicKey));
});

test("only plain versions and addresses without spaces", () => {
  const { privateKey } = generateKeyPairSync("ed25519");
  assert.throws(() => makeManifest("0.2.0-beta", "", [], privateKey), /major\.minor\.patch/);
  assert.equal(releaseUrl("1.0.0", "a b.exe"), "https://github.com/bleedeesh/ourcamp/releases/download/v1.0.0/a%20b.exe");
});
