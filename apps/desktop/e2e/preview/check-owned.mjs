// Runs `tsc --noEmit` over the whole project (agents share one worktree, so
// the compiler sees every package's work in progress) and fails only on
// diagnostics in files the named package owns (hub-rebuild-plan.md 2.2, 6.1).
// Diagnostics elsewhere are printed for context but never fail the run: they
// belong to another package's unfinished step.
//
//   node e2e/preview/check-owned.mjs --package P3
//
// Ownership comes from ownership.json (built from the plan's section 4):
// a key with no prefix is relative to `src/`; a key starting with
// `apps/desktop/` is relative to the repository root. A package may also
// hold `prefixes` (apps/desktop/-relative) that claim every path under them,
// for the two directories the plan grants wholesale (P0's `e2e/preview/`,
// P12's broader `e2e/`); the longest matching prefix wins.

import { createRequire } from "node:module";
import { spawnSync } from "node:child_process";
import { readFileSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

import { loadOwnership, ownerOf } from "./ownership.mjs";

const here = path.dirname(fileURLToPath(import.meta.url));
const desktopDir = path.resolve(here, "..", "..");
const require = createRequire(import.meta.url);

function parseArgs(argv) {
  let packageId = null;
  for (let index = 0; index < argv.length; index += 1) {
    if (argv[index] === "--package") {
      packageId = argv[index + 1] ?? null;
      index += 1;
    } else {
      throw new Error(`unknown option ${argv[index]}`);
    }
  }
  if (packageId === null) throw new Error("usage: check-owned.mjs --package <id>");
  return { packageId };
}

/** The tsc-reported path (already relative to `apps/desktop`, the tool's cwd) as an ownership.json key. */
function ownershipKey(tscRelativePath) {
  const normalized = tscRelativePath.replace(/\\/gu, "/");
  return normalized.startsWith("src/") ? normalized.slice(4) : `apps/desktop/${normalized}`;
}

const DIAGNOSTIC_START = /^(\S.*?)\((\d+),(\d+)\): (error|warning) (TS\d+): (.*)$/u;

/** Groups tsc's `--pretty false` output into one entry per diagnostic (continuation lines start with whitespace). */
function parseDiagnostics(output) {
  const diagnostics = [];
  for (const line of output.split(/\r?\n/u)) {
    if (line.length === 0) continue;
    const match = DIAGNOSTIC_START.exec(line);
    if (match !== null) {
      const [, file, lineNumber, column, category, code, message] = match;
      diagnostics.push({ file, lineNumber, column, category, code, message, extra: [] });
    } else if (diagnostics.length > 0) {
      diagnostics.at(-1).extra.push(line);
    }
  }
  return diagnostics;
}

function formatDiagnostic(diagnostic) {
  const head = `${diagnostic.file}(${diagnostic.lineNumber},${diagnostic.column}): ${diagnostic.category} ${diagnostic.code}: ${diagnostic.message}`;
  return [head, ...diagnostic.extra].join("\n");
}

/** The `tsc` entry point, found from `typescript`'s own `bin` field: `require.resolve("typescript/bin/tsc")` fails because this package's `exports` map does not list that subpath. */
function resolveTsc() {
  const packageJsonPath = require.resolve("typescript/package.json");
  const packageDir = path.dirname(packageJsonPath);
  const pkg = JSON.parse(readFileSync(packageJsonPath, "utf8"));
  const binPath = typeof pkg.bin === "string" ? pkg.bin : pkg.bin.tsc;
  return path.join(packageDir, binPath);
}

function runTsc() {
  const tscBin = resolveTsc();
  const result = spawnSync(process.execPath, [tscBin, "--noEmit", "--pretty", "false"], {
    cwd: desktopDir,
    encoding: "utf8",
  });
  if (result.error) throw result.error;
  // tsc writes diagnostics to stdout and exits 1 when there are any; a
  // non-zero exit with empty stdout means it could not run at all.
  if (result.status !== 0 && result.stdout.trim().length === 0) {
    process.stderr.write(result.stderr);
    throw new Error(`tsc exited ${result.status} with no diagnostics on stdout`);
  }
  return result.stdout;
}

const { packageId } = parseArgs(process.argv.slice(2));
const ownership = loadOwnership();
if (!Object.hasOwn(ownership.packages, packageId)) {
  throw new Error(`unknown package ${packageId} (see ownership.json)`);
}

const output = runTsc();
const diagnostics = parseDiagnostics(output);
const owned = [];
const elsewhere = [];
for (const diagnostic of diagnostics) {
  const key = ownershipKey(diagnostic.file);
  if (ownerOf(ownership, key) === packageId) owned.push(diagnostic);
  else elsewhere.push(diagnostic);
}

if (elsewhere.length > 0) {
  process.stdout.write(
    `${elsewhere.length} diagnostic(s) outside ${packageId}'s ownership (other packages' work in progress, ignored):\n`,
  );
  for (const diagnostic of elsewhere) process.stdout.write(`  ${formatDiagnostic(diagnostic)}\n`);
}

if (owned.length > 0) {
  process.stdout.write(`${owned.length} diagnostic(s) in files ${packageId} owns:\n`);
  for (const diagnostic of owned) process.stdout.write(`${formatDiagnostic(diagnostic)}\n`);
  process.exitCode = 1;
} else {
  process.stdout.write(`${packageId}: no diagnostics in owned files (${diagnostics.length} total on the tree).\n`);
}
