// Cargo's runner in CI's Windows test jobs (CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_RUNNER): cargo hands
// it each test program, and it runs only the tests scripts/windows-tests.mjs chose for that
// program's package, by their exact names. A plain libtest filter is a substring that every
// program of the job would get, so `tests::` of one package would run nearly all of the others.
//
// Usage: node scripts/windows-test-runner.mjs PROGRAM [LIBTEST ARGUMENT...]
import { spawnSync } from "node:child_process";
import path from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";
import { windowsTests } from "./windows-tests.mjs";

// A Windows command line holds 32,767 characters, the program and the other arguments included.
const NAMES_LENGTH = 30_000;

// The tests of a program (its `--list --format terse`) that are chosen, in the program's order.
export function chosenOf(listing, chosen) {
  return [...listing.matchAll(/^(.*): test\r?$/gm)].map(([, name]) => name).filter((name) => chosen.has(name));
}

export function chunksOf(names, length = NAMES_LENGTH) {
  const chunks = [];
  let used = length;
  for (const name of names) {
    if (used + name.length + 1 > length) { chunks.push([]); used = 0; }
    chunks.at(-1).push(name);
    used += name.length + 1;
  }
  return chunks;
}

// The first failure's exit code, or 0. Every chunk runs, so every failure is listed.
export function run(program, args, chosen) {
  const list = spawnSync(program, ["--list", "--format", "terse"], { encoding: "utf8", maxBuffer: 1 << 26 });
  if (list.status !== 0) {
    console.error(`${program} did not list its tests: ${list.error ?? list.stderr}`);
    return 1;
  }
  let code = 0;
  for (const names of chunksOf(chosenOf(list.stdout, chosen))) {
    const { status, error } = spawnSync(program, [...args, "--exact", ...names], { stdio: "inherit" });
    if (error) console.error(`${program}: ${error}`);
    code ||= status ?? 1;
  }
  return code;
}

if (process.argv[1] && import.meta.url === pathToFileURL(path.resolve(process.argv[1])).href) {
  const [program, ...args] = process.argv.slice(2);
  // Cargo names the package whose program it runs.
  const tests = windowsTests().get(process.env.CARGO_PKG_NAME);
  if (!program || !tests) throw new Error(`usage: cargo's runner for ${path.basename(fileURLToPath(import.meta.url))}; package ${process.env.CARGO_PKG_NAME}`);
  process.exitCode = run(program, args, new Set(tests.filter(({ chosen }) => chosen).map(({ name }) => name)));
}
