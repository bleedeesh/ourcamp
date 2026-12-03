import assert from "node:assert/strict";
import { generateKeyPairSync } from "node:crypto";
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";

import { appOf, releaseName, signRelease } from "./sign-release.ts";
import { publicKeyHex, type Manifest } from "./update-manifest.ts";

test("Tauri's installers get the release's names", () => {
  assert.equal(releaseName("OurCamp_0.2.0_x64-setup.exe", "0.2.0"), "OurCamp-0.2.0-windows-x64.exe");
  assert.equal(releaseName("OurCamp Server_0.2.0_x64-setup.exe", "0.2.0"), "OurCamp-Server-0.2.0-windows-x64.exe");
  assert.equal(releaseName("OurCamp_0.1.0_x64-setup.exe", "0.2.0"), null, "an older build");
  assert.equal(releaseName("OurCamp_0.2.0_x64-setup.nsis.zip", "0.2.0"), null);
});

test("only the two installers of this version are signed", () => {
  assert.equal(appOf("OurCamp-0.2.0-windows-x64.exe", "0.2.0"), "desktop");
  assert.equal(appOf("OurCamp-Server-0.2.0-windows-x64.exe", "0.2.0"), "server");
  assert.equal(appOf("OurCamp-0.1.0-windows-x64.exe", "0.2.0"), null, "an older build");
  assert.equal(appOf("OurCamp-Server-0.2.0-linux-x64.tar.gz", "0.2.0"), null, "not an installer");
  assert.equal(appOf("OurCamp_0.2.0_x64-setup.exe", "0.2.0"), null, "Tauri's name, not the release's");
  assert.equal(appOf("OurCamp-0.2.0-macos.app.tar.gz", "0.2.0"), "desktop-macos");
  assert.equal(appOf("OurCamp-0.2.0-macos.dmg", "0.2.0"), null, "for people, not for updates");
});

function release(): { folder: string; key: string; builtIn: string } {
  const folder = mkdtempSync(join(tmpdir(), "oc-sign-"));
  const { privateKey } = generateKeyPairSync("ed25519");
  const key = `${folder}.pem`;
  writeFileSync(key, privateKey.export({ format: "pem", type: "pkcs8" }));
  writeFileSync(join(folder, "OurCamp-0.2.0-windows-x64.exe"), "client");
  writeFileSync(join(folder, "OurCamp-Server-0.2.0-windows-x64.exe"), "server");
  writeFileSync(join(folder, "OurCamp-0.2.0-macos.app.tar.gz"), "mac");
  writeFileSync(join(folder, "OurCamp-0.2.0-macos.dmg"), "mac for people");
  return { folder, key, builtIn: publicKeyHex(privateKey) };
}

test("a release is signed with the built-in key and nothing else", () => {
  const { folder, key, builtIn } = release();
  try {
    signRelease(folder, "0.2.0", key, "Что нового", builtIn);
    const manifest = JSON.parse(readFileSync(join(folder, "latest.json"), "utf8")) as Manifest;
    assert.equal(manifest.notes, "Что нового");
    assert.deepEqual(Object.keys(manifest.apps).sort(), ["desktop", "desktop-macos", "server"]);
    assert.match(manifest.apps["desktop-macos"]!.url, /\/v0\.2\.0\/OurCamp-0\.2\.0-macos\.app\.tar\.gz$/);
    assert.match(manifest.apps.server!.url, /\/v0\.2\.0\/OurCamp-Server-0\.2\.0-windows-x64\.exe$/);

    const other = publicKeyHex(generateKeyPairSync("ed25519").publicKey);
    assert.throws(() => signRelease(folder, "0.2.0", key, "", other), /not the key in update-key\.pub/);
    assert.throws(() => signRelease(folder, "0.2.0", key, "", ""), /not the key/, "no key built in yet");
    assert.throws(() => signRelease(folder, "0.3.0", key, "", builtIn), /found: none/);
    rmSync(join(folder, "OurCamp-0.2.0-macos.app.tar.gz"));
    assert.throws(() => signRelease(folder, "0.2.0", key, "", builtIn), /found: desktop,server/, "a system left out");
  } finally {
    rmSync(folder, { recursive: true, force: true });
    rmSync(key, { force: true });
  }
});
