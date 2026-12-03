import { test } from "node:test";
import assert from "node:assert/strict";
import { megabytes, pickDownloads } from "../site/releases.js";

const asset = (name: string, size = 1) => ({
  name,
  size,
  browser_download_url: `https://github.com/bleedeesh/ourcamp/releases/download/v0.1.2/${name}`,
});

test("every file of a release finds its download", () => {
  const { version, files } = pickDownloads({
    tag_name: "v0.1.2",
    assets: [
      asset("latest.json"),
      asset("OurCamp-0.1.2-windows-x64.exe", 24_926_761),
      asset("OurCamp-0.1.2-macos.dmg"),
      asset("OurCamp-0.1.2-macos.app.tar.gz"),
      asset("OurCamp-Server-0.1.2-windows-x64.exe"),
      asset("OurCamp-Server-0.1.2-linux-x64.tar.gz"),
      asset("OurCamp-Server-0.1.2-linux-arm64.tar.gz"),
    ],
  });
  assert.equal(version, "0.1.2");
  assert.deepEqual(Object.keys(files).sort(), ["app", "appMac", "serverLinuxArm64", "serverLinuxX64", "serverWindows"]);
  assert.equal(files.app?.size, 24_926_761);
  assert.match(files.serverWindows?.url ?? "", /OurCamp-Server-0\.1\.2-windows-x64\.exe$/);
  assert.match(files.appMac?.url ?? "", /OurCamp-0\.1\.2-macos\.dmg$/, "the .dmg, not the update archive");
});

test("a missing or foreign file is left to the releases page", () => {
  const { files } = pickDownloads({
    tag_name: "v0.1.2",
    assets: [asset("OurCamp-0.1.1-windows-x64.exe"), asset("OurCamp-Server-0.1.2-windows-x64.exe.sig")],
  });
  assert.deepEqual(files, {});
});

test("a tag that is not a version gives nothing", () => {
  assert.deepEqual(pickDownloads({ tag_name: "nightly", assets: [asset("OurCamp-0.1.2-windows-x64.exe")] }), {
    version: null,
    files: {},
  });
  assert.deepEqual(pickDownloads({}), { version: null, files: {} });
});

test("sizes are whole megabytes in the page's language", () => {
  assert.equal(megabytes(24_926_761, "en"), "25 MB");
  assert.equal(megabytes(19_331_405, "ru"), "19 МБ");
  assert.equal(megabytes(10, "en"), "1 MB");
});
