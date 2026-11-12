// Runs the motion harness against the production preview build, not the dev
// server. The budgets in `motion.mjs` (capture frame, long frames) are about
// the shipped app; React's development build (`jsxDEV`, dev-only checks) adds
// 60-100 ms to an experience switch and channel mount, which made those
// budgets fail on a dev server while the production bundle was well inside
// them. Everything else is forwarded unchanged.
//
//   npm run preview:motion:prod -- --transitions experience-switch --look sky-light,night-dark --cpu 1 --scale 1.5
//
// Builds with `.env.preview` (`VITE_HUB_PREVIEW=1`, mock backend included),
// serves `dist` on a local port, waits for it, then runs motion.mjs against it.

import { spawn } from "node:child_process";
import { fileURLToPath } from "node:url";

const desktop = fileURLToPath(new URL("../../", import.meta.url));
const vite = fileURLToPath(new URL("../../node_modules/vite/bin/vite.js", import.meta.url));
const motion = fileURLToPath(new URL("./motion.mjs", import.meta.url));
const port = "1432";
/**
 * Keep the harness bundle out of Tauri's `frontendDist` (`dist`) and out of the unignored
 * `apps/desktop/target`; the repository's `/target/` is git-ignored. Vite resolves this
 * relative to the desktop package, so `../../target` is the repo root.
 */
const outDir = "../../target/motion-preview";

function npmCommand() {
  return process.platform === "win32" ? "npm.cmd" : "npm";
}

function run(command, args, options = {}) {
  return new Promise((resolve, reject) => {
    const child = spawn(command, args, { cwd: desktop, stdio: "inherit", ...options });
    child.on("error", reject);
    child.on("exit", (code, signal) => {
      if (signal !== null) resolve(1);
      else resolve(code ?? 1);
    });
  });
}

async function waitForServer(url, timeoutMs = 30_000) {
  const deadline = Date.now() + timeoutMs;
  while (Date.now() < deadline) {
    try {
      const response = await fetch(url);
      if (response.ok) return;
    } catch {
      // not listening yet
    }
    await new Promise((resolve) => setTimeout(resolve, 100));
  }
  throw new Error(`preview server did not answer on ${url} within ${timeoutMs}ms`);
}

const forwarded = process.argv.slice(2).filter((arg, index, args) => {
  if (arg === "--port") return false;
  return args[index - 1] !== "--port";
});

const buildCode = await run(npmCommand(), ["run", "build:web", "--", "--mode", "preview", "--logLevel", "warn",
  "--outDir", outDir, "--emptyOutDir"], {
  shell: process.platform === "win32",
});
if (buildCode !== 0) process.exit(buildCode);

const server = spawn(process.execPath, [vite, "preview", "--configLoader", "runner", "--host", "127.0.0.1",
  "--port", port, "--strictPort", "--outDir", outDir], {
  cwd: desktop,
  stdio: ["ignore", "pipe", "pipe"],
});
server.stdout.on("data", (chunk) => process.stdout.write(chunk));
server.stderr.on("data", (chunk) => process.stderr.write(chunk));

let stopping = false;
const stop = () => {
  if (stopping) return;
  stopping = true;
  server.kill();
};
process.on("SIGINT", () => { stop(); process.exit(130); });
process.on("SIGTERM", () => { stop(); process.exit(143); });

try {
  await waitForServer(`http://127.0.0.1:${port}/`);
  const code = await run(process.execPath, [motion, "--port", port, ...forwarded]);
  process.exitCode = code;
} finally {
  stop();
}
