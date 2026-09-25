// The only way a package commits while every agent shares one worktree and
// therefore one git index (hub-rebuild-plan.md 2.2): serialises with a
// machine-wide lock file, stages only the named package's changed and new
// files (per ownership.json), and commits exactly those paths, so another
// agent's staged work never rides along.
//
//   node e2e/preview/commit-owned.mjs --package P3 -m path/to/message.txt
//
// The orchestrator runs this, never a package agent (hub-rebuild-plan.md
// 2.2: "agents never commit").

import { execFileSync } from "node:child_process";
import { readFileSync, rmSync, statSync, writeFileSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

import { loadOwnership, ownerOf } from "./ownership.mjs";

const here = path.dirname(fileURLToPath(import.meta.url));

const LOCK_RETRY_MS = 250;
const LOCK_STALE_MS = 120_000;
const LOCK_WAIT_TIMEOUT_MS = 10 * 60_000;
const COMMIT_PREFIXES = ["feat(desktop-ui): ", "refactor(desktop-ui): ", "fix(desktop-ui): "];

function parseArgs(argv) {
  let packageId = null;
  let messageFile = null;
  for (let index = 0; index < argv.length; index += 1) {
    const flag = argv[index];
    if (flag === "--package") {
      packageId = argv[index + 1] ?? null;
      index += 1;
    } else if (flag === "-m" || flag === "--message-file") {
      messageFile = argv[index + 1] ?? null;
      index += 1;
    } else {
      throw new Error(`unknown option ${flag}`);
    }
  }
  if (packageId === null || messageFile === null) {
    throw new Error("usage: commit-owned.mjs --package <id> -m <message-file>");
  }
  return { packageId, messageFile };
}

function git(repoRoot, args) {
  return execFileSync("git", ["-C", repoRoot, ...args], { encoding: "utf8" });
}

function repoRoot() {
  return git(here, ["rev-parse", "--show-toplevel"]).trim();
}

/** This worktree's own git directory: a worktree's `.git` is a file pointing elsewhere, never a plain directory. */
function gitDir(root) {
  const reported = git(root, ["rev-parse", "--git-dir"]).trim();
  return path.isAbsolute(reported) ? reported : path.join(root, reported);
}

/** Waits for and returns an exclusive hold on `<gitDir>/hub-commit.lock`; a lock older than 120 s is stale. */
function acquireLock(root) {
  const lockPath = path.join(gitDir(root), "hub-commit.lock");
  const deadline = Date.now() + LOCK_WAIT_TIMEOUT_MS;
  for (;;) {
    try {
      writeFileSync(lockPath, `${process.pid}\n`, { flag: "wx" });
      return lockPath;
    } catch (error) {
      if (error.code !== "EEXIST") throw error;
      let age = 0;
      try {
        age = Date.now() - statSync(lockPath).mtimeMs;
      } catch {
        continue; // the lock disappeared between the failed create and this stat; retry immediately
      }
      if (age > LOCK_STALE_MS) {
        rmSync(lockPath, { force: true });
        continue;
      }
      if (Date.now() > deadline) {
        throw new Error(`timed out waiting for ${lockPath} (held for over ${Math.round(age / 1000)}s)`);
      }
      sleepSync(LOCK_RETRY_MS);
    }
  }
}

function releaseLock(lockPath) {
  rmSync(lockPath, { force: true });
}

/** Blocks the current thread for `ms`, so the lock-wait loop stays synchronous. */
function sleepSync(ms) {
  Atomics.wait(new Int32Array(new SharedArrayBuffer(4)), 0, 0, ms);
}

/**
 * The changed paths of `git status --porcelain=v1 -z --untracked-files=all`:
 * every untracked file is listed on its own (a plain `--porcelain` collapses a
 * new directory into one `dir/` entry, which would drop its files), paths are
 * never quoted, and a rename or copy keeps its new side (the original path
 * follows as its own NUL-terminated field and is skipped).
 */
function changedPaths(statusOutput) {
  const fields = statusOutput.split("\0");
  const paths = [];
  for (let index = 0; index < fields.length; index += 1) {
    const field = fields[index];
    if (field.length === 0) continue;
    const status = field.slice(0, 2);
    paths.push(field.slice(3));
    if (status.includes("R") || status.includes("C")) index += 1;
  }
  return paths;
}

/** The ownership.json key for a repo-root-relative path under `apps/desktop/`, or `null` outside it. */
function ownershipKey(repoRelativePath) {
  const desktopPrefix = "apps/desktop/";
  if (!repoRelativePath.startsWith(desktopPrefix)) return null;
  const rest = repoRelativePath.slice(desktopPrefix.length);
  const srcPrefix = "src/";
  return rest.startsWith(srcPrefix) ? rest.slice(srcPrefix.length) : `${desktopPrefix}${rest}`;
}

function assertMessagePrefix(message) {
  if (!COMMIT_PREFIXES.some((prefix) => message.startsWith(prefix))) {
    throw new Error(
      `commit message must start with one of ${COMMIT_PREFIXES.map((p) => JSON.stringify(p)).join(" or ")}`,
    );
  }
}

const { packageId, messageFile } = parseArgs(process.argv.slice(2));
const ownership = loadOwnership();
if (!Object.hasOwn(ownership.packages, packageId)) {
  throw new Error(`unknown package ${packageId} (see ownership.json)`);
}
const message = readFileSync(messageFile, "utf8");
assertMessagePrefix(message);

const root = repoRoot();
const lockPath = acquireLock(root);
try {
  const status = git(root, ["status", "--porcelain=v1", "-z", "--untracked-files=all"]);
  const owned = [];
  for (const changedPath of changedPaths(status)) {
    const key = ownershipKey(changedPath);
    if (key !== null && ownerOf(ownership, key) === packageId) owned.push(changedPath);
  }
  if (owned.length === 0) {
    throw new Error(`no changed or new files owned by ${packageId}; nothing to commit`);
  }
  owned.sort();
  git(root, ["add", "--", ...owned]);
  git(root, ["commit", "-F", messageFile, "--only", "--", ...owned]);
  process.stdout.write(`committed ${owned.length} file(s) for ${packageId}:\n`);
  for (const changedPath of owned) process.stdout.write(`  ${changedPath}\n`);
} finally {
  releaseLock(lockPath);
}
