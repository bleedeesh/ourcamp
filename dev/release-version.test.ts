import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { test } from "node:test";

import { mismatches, readVersions, versionOf, VERSION_FILES, withVersion } from "./release-version.ts";

const root = join(import.meta.dirname, "..");
const read = (file: string) => readFileSync(join(root, file), "utf8");

test("a tag is v and three numbers", () => {
  assert.equal(versionOf("v0.2.0"), "0.2.0");
  assert.equal(versionOf("1.10.3"), "1.10.3");
  for (const tag of ["v0.2", "v0.2.0-beta", "release-1", ""]) assert.throws(() => versionOf(tag), /not v/);
});

test("every file of the project has one version, the same", () => {
  const versions = readVersions(read);
  assert.equal(versions.size, VERSION_FILES.length);
  const [first] = versions.values();
  assert.deepEqual(mismatches(versions, first), []);
});

test("setting a version touches only the version line", () => {
  for (const { file, pattern } of VERSION_FILES) {
    const before = read(file);
    const after = withVersion(before, pattern, "9.8.7");
    assert.equal(readVersions((f) => (f === file ? after : read(f))).get(file), "9.8.7", file);
    assert.equal(after.length - before.length, "9.8.7".length - readVersions(read).get(file)!.length, file);
  }
});

test("a file that disagrees is named", () => {
  const versions = new Map([["a.json", "0.2.0"], ["b.toml", "0.1.0"]]);
  assert.deepEqual(mismatches(versions, "0.2.0"), ["b.toml: 0.1.0"]);
});
