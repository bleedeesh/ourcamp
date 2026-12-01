// Crash dumps of the Windows tests in CI (ADR-0089). A native crash (`STATUS_ACCESS_VIOLATION`)
// kills the whole test binary without a word about where; Windows Error Reporting can keep a
// dump of it, and `cdb` can turn the dump into stacks in the log.
//
//   node dev/crash-dumps.ts enable <dumps>
//     Before the tests: WER writes a dump of every crashing process into <dumps>. Machine-wide,
//     so only for a throwaway CI runner — never run it on your own computer.
//   node dev/crash-dumps.ts report <dumps> <build> <out>
//     After a failure: the stacks of every dump go to the log; each dump with its test binary
//     and .pdb (found under <build>, `target/debug`) goes to <out> for the artifact. Exits 0:
//     the failed step already failed the job.

import { execFileSync } from "node:child_process";
import { copyFileSync, existsSync, mkdirSync, readdirSync } from "node:fs";
import { basename, dirname, join, resolve } from "node:path";

/** Where WER looks for "keep a dump" (the LocalDumps feature). */
const LOCAL_DUMPS = String.raw`HKLM\SOFTWARE\Microsoft\Windows\Windows Error Reporting\LocalDumps`;
/** 1 = a minidump: every thread's stack, no heap. Megabytes, not the gigabytes of a full one. */
const DUMP_TYPE = 1;
/** WER keeps this many and drops older ones. */
const DUMP_COUNT = 5;

/** What `cdb` does with a dump: the crash, its registers, its stack, then every thread's. */
export const CDB_SCRIPT = ".lastevent; .ecxr; r; kn 60; ~*kn 25; q";

/** `reg add` calls that switch LocalDumps on for every program. */
export function enableCommands(folder: string): string[][] {
  const value = (name: string, type: string, data: string) => ["add", LOCAL_DUMPS, "/v", name, "/t", type, "/d", data, "/f"];
  return [
    value("DumpFolder", "REG_EXPAND_SZ", folder),
    value("DumpType", "REG_DWORD", String(DUMP_TYPE)),
    value("DumpCount", "REG_DWORD", String(DUMP_COUNT)),
  ];
}

/** WER names a dump `<program>.<pid>.dmp`: the program, or null for anything else. */
export function programOf(dump: string): string | null {
  const match = /^(.+\.exe)\.\d+\.dmp$/i.exec(dump);
  return match ? match[1] : null;
}

/** Cargo puts a test binary's symbols next to it: `name-hash.exe` → `name-hash.pdb`. */
export function pdbOf(program: string): string {
  return program.replace(/\.exe$/i, ".pdb");
}

/**
 * Where cargo put `name` among `files`: `deps/` once, `build/<package>/<hash>/out/` with its
 * newer build directory layout. The first found, or null.
 */
export function findUnder(name: string, files: readonly string[]): string | null {
  const wanted = name.toLowerCase();
  return files.find((file) => basename(file).toLowerCase() === wanted) ?? null;
}

/** The debugger from the Windows SDK, wherever the image put it. */
export function findCdb(env: NodeJS.ProcessEnv, exists: (path: string) => boolean): string | null {
  const roots = [env["ProgramFiles(x86)"], env.ProgramFiles].filter((r): r is string => r !== undefined);
  for (const root of roots) {
    const cdb = join(root, "Windows Kits", "10", "Debuggers", "x64", "cdb.exe");
    if (exists(cdb)) return cdb;
  }
  return null;
}

function enable(folder: string): void {
  mkdirSync(folder, { recursive: true });
  for (const args of enableCommands(resolve(folder))) execFileSync("reg", args, { stdio: "inherit" });
  console.log(`crash dumps: on, into ${resolve(folder)}`);
}

/** Every file under `dir`; nothing if it cannot be read. */
function walk(dir: string): string[] {
  try {
    return readdirSync(dir, { recursive: true, encoding: "utf8" }).map((f) => join(dir, f));
  } catch {
    return [];
  }
}

/** WER writes the dump after the process is gone: wait for WerFault to finish, up to a minute. */
function settle(): void {
  for (let i = 0; i < 60; i++) {
    const running = execFileSync("tasklist", ["/FI", "IMAGENAME eq WerFault.exe", "/NH"], { encoding: "utf8" });
    if (!running.includes("WerFault.exe")) return;
    execFileSync("powershell", ["-NoProfile", "-Command", "Start-Sleep -Seconds 1"]);
  }
}

function report(folder: string, build: string, out: string): void {
  settle();
  const dumps = existsSync(folder) ? readdirSync(folder).filter((f) => f.toLowerCase().endsWith(".dmp")) : [];
  if (dumps.length === 0) {
    console.log("crash dumps: none — the failure was not a native crash");
    return;
  }
  mkdirSync(out, { recursive: true });
  const cdb = findCdb(process.env, existsSync);
  if (cdb === null) console.log("crash dumps: no cdb.exe on this runner, only the artifact");
  const files = walk(build);

  for (const dump of dumps) {
    const program = programOf(dump);
    const binary = program === null ? null : findUnder(program, files);
    const symbolsOf = program === null ? null : findUnder(pdbOf(program), files);
    for (const file of [join(folder, dump), binary, symbolsOf]) {
      if (file !== null) copyFileSync(file, join(out, basename(file)));
    }

    if (cdb === null) continue;
    // Our symbols beside the binary; Windows' own from Microsoft's server, cached beside the dumps.
    const ours = binary === null ? resolve(build) : dirname(resolve(binary));
    const symbols = `${ours};cache*${resolve(folder, "symbols")};srv*https://msdl.microsoft.com/download/symbols`;
    console.log(`::group::stacks of ${dump}`);
    try {
      // A minidump holds no code: the binary itself (-i) gives cdb the unwind tables.
      const text = execFileSync(cdb, ["-z", join(folder, dump), "-y", symbols, "-i", ours, "-c", CDB_SCRIPT], {
        encoding: "utf8",
        timeout: 10 * 60 * 1000,
        maxBuffer: 64 * 1024 * 1024,
      });
      console.log(text);
    } catch (e) {
      console.log(`cdb failed on ${dump}: ${e instanceof Error ? e.message : String(e)}`);
    }
    console.log("::endgroup::");
  }
}

function main(): void {
  const [command, ...args] = process.argv.slice(2);
  if (command === "enable" && args.length === 1) return enable(args[0]);
  if (command === "report" && args.length === 3) return report(args[0], args[1], args[2]);
  console.error("usage: crash-dumps.ts enable <dumps> | report <dumps> <build> <out>");
  process.exitCode = 2;
}

// Run, not imported (`import.meta.main` is newer than the Node of CI).
if (process.argv[1] && resolve(process.argv[1]) === import.meta.filename) main();
