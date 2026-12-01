import assert from "node:assert/strict";
import { join } from "node:path";
import { test } from "node:test";

import { enableCommands, findCdb, findUnder, pdbOf, programOf } from "./crash-dumps.ts";

test("LocalDumps is switched on with a folder, minidumps and a limit", () => {
  const calls = enableCommands(String.raw`D:\a\_temp\dumps`);
  const values = Object.fromEntries(calls.map((args) => [args[3], [args[5], args[7]]]));
  assert.deepEqual(values, {
    DumpFolder: ["REG_EXPAND_SZ", String.raw`D:\a\_temp\dumps`],
    DumpType: ["REG_DWORD", "1"],
    DumpCount: ["REG_DWORD", "5"],
  });
  for (const args of calls) {
    assert.equal(args[0], "add");
    assert.match(args[1], /Windows Error Reporting\\LocalDumps$/);
    assert.equal(args.at(-1), "/f", "no question on a runner");
  }
});

test("a dump names its program; the program's symbols sit beside it", () => {
  const program = programOf("ourcamp_desktop-3f9a1c2b.exe.7124.dmp");
  assert.equal(program, "ourcamp_desktop-3f9a1c2b.exe");
  assert.equal(pdbOf(program!), "ourcamp_desktop-3f9a1c2b.pdb");
  assert.equal(programOf("notes.txt"), null);
  assert.equal(programOf("something.dmp"), null);
});

test("cdb is looked for in the SDK under both Program Files", () => {
  const env = { "ProgramFiles(x86)": String.raw`C:\Program Files (x86)`, ProgramFiles: String.raw`C:\Program Files` };
  const x64 = join(String.raw`C:\Program Files`, "Windows Kits", "10", "Debuggers", "x64", "cdb.exe");
  assert.equal(findCdb(env, (p) => p === x64), x64);
  assert.equal(findCdb(env, () => false), null);
});

test("a test binary is found wherever cargo put it", () => {
  const files = [
    join("target", "debug", "deps", "oc_audio-1.exe"),
    join("target", "debug", "build", "oc-server", "fcee98", "out", "crash_probe-fcee98.exe"),
  ];
  assert.equal(findUnder("crash_probe-FCEE98.exe", files), files[1]);
  assert.equal(findUnder("oc_audio-1.exe", files), files[0]);
  assert.equal(findUnder("gone.exe", files), null);
});
