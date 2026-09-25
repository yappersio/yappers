// Screenshots the dev-only preview (`npm run dev:preview`) for a list of
// (scenario, route, theme, color scheme, viewport) cases into
// e2e/preview/out/<case>.png. Reuses a preview server already listening on
// 127.0.0.1:1430, else starts one for the run. Drives Windows' Microsoft Edge
// headless through playwright-core when it is installed, else the visual
// harness's bundled Chromium.
//
//   node e2e/preview/capture.mjs [--scenario a,b] [--route a,b] [--viewport 1440x900,1024x700]
//     [--theme a,b] [--scheme dark,light] [--browser edge|chromium] [--settle ms] [--list]
//
// `--route` filters by the route keys below; `--theme` adds `?theme=` (none by
// default, the current look); `--list` prints the cases without capturing.

import { spawn } from "node:child_process";
import { access, mkdir } from "node:fs/promises";
import path from "node:path";
import { fileURLToPath } from "node:url";

import { chromium } from "playwright-core";

import { launchBundledChromium } from "../visual/compare.mjs";
import { PREVIEW_SCENARIO_NAMES, previewIds } from "./index.mjs";

const here = path.dirname(fileURLToPath(import.meta.url));
const desktopDir = path.resolve(here, "..", "..");
const outDir = path.join(here, "out");
const vite = path.join(desktopDir, "node_modules", "vite", "bin", "vite.js");
const origin = "http://127.0.0.1:1430";
const edgePath = "C:/Program Files (x86)/Microsoft/Edge/Application/msedge.exe";

const { space, channel, account } = previewIds;
const channelRoute = (spaceKey, channelKey) =>
  `/spaces/${space(spaceKey)}/channels/${channel(spaceKey, channelKey)}`;

/** Every product route worth a screenshot, by key; `entry` opens whatever the app opens first. */
const ROUTES = {
  entry: null,
  home: "/home",
  people: "/people",
  messages: "/messages",
  "messages-aiko": `/messages/classic/${account("aiko")}`,
  "messages-elif": `/messages/classic/${account("elif")}`,
  spaces: "/spaces",
  tokyo: `/spaces/${space("tokyo")}`,
  "tokyo-general": channelRoute("tokyo", "general"),
  "tokyo-trip-planning": channelRoute("tokyo", "trip-planning"),
  "tokyo-mods": channelRoute("tokyo", "mods"),
  "tokyo-lounge": channelRoute("tokyo", "lounge"),
  "istanbul-genel": channelRoute("istanbul", "genel"),
  "hub-dev-dev": channelRoute("hub-dev", "dev"),
  "hub-dev-releases": channelRoute("hub-dev", "releases"),
  "night-owls-late-night": channelRoute("night-owls", "late-night"),
  "film-club-watchlist": channelRoute("film-club", "watchlist"),
  "sunday-hikes": `/spaces/${space("sunday-hikes")}`,
  "sunday-hikes-general": channelRoute("sunday-hikes", "general"),
  devices: "/devices",
  activity: "/activity",
  settings: "/settings",
  ...Object.fromEntries(
    [
      "general",
      "profile",
      "appearance",
      "language",
      "privacy",
      "contribution",
      "voice",
      "mailbox",
      "network",
      "desktop",
      "devices",
      "about",
    ].map((section) => [`settings-${section}`, `/settings/${section}`]),
  ),
};

/** The routes each scenario makes sense on. */
const SCENARIO_ROUTES = {
  default: Object.keys(ROUTES).filter(
    (key) => key !== "entry" && !key.startsWith("sunday-hikes"),
  ),
  "voice-connected": ["home", "spaces", "tokyo", "tokyo-general", "tokyo-lounge", "hub-dev-dev"],
  empty: ["home", "people", "messages", "spaces", "activity", "devices", "settings-mailbox"],
  "new-space": ["spaces", "sunday-hikes", "sunday-hikes-general"],
  loading: [
    "home",
    "people",
    "messages-aiko",
    "tokyo",
    "tokyo-general",
    "activity",
    "settings-voice",
  ],
  error: ["tokyo", "tokyo-general", "tokyo-lounge", "settings-voice", "settings-mailbox"],
  onboarding: ["entry"],
  offline: ["home", "messages-aiko", "tokyo", "tokyo-general", "activity", "settings-mailbox"],
  startup: ["entry"],
};

function parseArgs(argv) {
  const options = {
    scenarios: PREVIEW_SCENARIO_NAMES,
    routes: null,
    viewports: ["1440x900", "1024x700"],
    themes: [null],
    schemes: ["dark"],
    browser: null,
    settleMs: 1_500,
    list: false,
  };
  const list = (value) => value.split(",").filter((entry) => entry.length > 0);
  for (let index = 0; index < argv.length; index += 1) {
    const flag = argv[index];
    const value = argv[index + 1];
    switch (flag) {
      case "--list":
        options.list = true;
        continue;
      case "--scenario":
        options.scenarios = list(value);
        break;
      case "--route":
        options.routes = list(value);
        break;
      case "--viewport":
        options.viewports = list(value);
        break;
      case "--theme":
        options.themes = list(value);
        break;
      case "--scheme":
        options.schemes = list(value);
        break;
      case "--browser":
        options.browser = value;
        break;
      case "--settle":
        options.settleMs = Number(value);
        break;
      default:
        throw new Error(`unknown option ${flag}`);
    }
    index += 1;
  }
  for (const scenario of options.scenarios) {
    if (!PREVIEW_SCENARIO_NAMES.includes(scenario)) throw new Error(`unknown scenario ${scenario}`);
  }
  for (const route of options.routes ?? []) {
    if (!Object.hasOwn(ROUTES, route)) throw new Error(`unknown route key ${route}`);
  }
  return options;
}

function buildCases(options) {
  const cases = [];
  for (const scenario of options.scenarios) {
    const routes = SCENARIO_ROUTES[scenario].filter(
      (key) => options.routes === null || options.routes.includes(key),
    );
    for (const routeKey of routes) {
      for (const theme of options.themes) {
        for (const scheme of options.schemes) {
          for (const viewport of options.viewports) {
            const [width, height] = viewport.split("x").map(Number);
            const query = new URLSearchParams({ scenario });
            if (ROUTES[routeKey] !== null) query.set("route", ROUTES[routeKey]);
            if (theme !== null) query.set("theme", theme);
            cases.push({
              name: [scenario, routeKey, `${theme ?? "base"}-${scheme}`, viewport].join("--"),
              url: `${origin}/?${query}`,
              scheme,
              width,
              height,
            });
          }
        }
      }
    }
  }
  return cases;
}

async function serverReady() {
  try {
    return (await fetch(origin)).ok;
  } catch {
    return false;
  }
}

async function startServer() {
  if (await serverReady()) return null;
  const server = spawn(
    process.execPath,
    [vite, "--mode", "preview", "--host", "127.0.0.1", "--port", "1430", "--strictPort"],
    { cwd: desktopDir, stdio: "ignore", windowsHide: true },
  );
  const deadline = Date.now() + 30_000;
  while (Date.now() < deadline) {
    if (server.exitCode !== null) throw new Error(`preview server exited with ${server.exitCode}`);
    if (await serverReady()) return server;
    await new Promise((resolve) => setTimeout(resolve, 100));
  }
  server.kill();
  throw new Error("preview server did not start within 30s");
}

async function stopServer(server) {
  if (server === null || server.exitCode !== null) return;
  server.kill();
  await Promise.race([
    new Promise((resolve) => server.once("exit", resolve)),
    new Promise((resolve) => setTimeout(resolve, 5_000)),
  ]);
}

async function launchBrowser(choice) {
  const edgeInstalled = await access(edgePath).then(
    () => true,
    () => false,
  );
  if (choice === "edge" || (choice === null && edgeInstalled)) {
    return chromium.launch({ executablePath: edgePath, headless: true });
  }
  return (await launchBundledChromium()).browser;
}

async function capture(browser, testCase, settleMs) {
  const context = await browser.newContext({
    viewport: { width: testCase.width, height: testCase.height },
    deviceScaleFactor: 1,
    colorScheme: testCase.scheme,
    locale: "en-US",
    timezoneId: "UTC",
  });
  const page = await context.newPage();
  const errors = [];
  page.on("pageerror", (error) => errors.push(error.message));
  try {
    await page.goto(testCase.url, { waitUntil: "load" });
    await page.waitForTimeout(settleMs);
    await page.screenshot({
      path: path.join(outDir, `${testCase.name}.png`),
      animations: "disabled",
    });
  } finally {
    await context.close();
  }
  return errors;
}

const options = parseArgs(process.argv.slice(2));
const cases = buildCases(options);
if (options.list) {
  for (const testCase of cases) process.stdout.write(`${testCase.name}  ${testCase.url}\n`);
  process.exit(0);
}

await mkdir(outDir, { recursive: true });
const server = await startServer();
let browser = null;
let failures = 0;
try {
  browser = await launchBrowser(options.browser);
  for (const testCase of cases) {
    const errors = await capture(browser, testCase, options.settleMs);
    failures += errors.length > 0 ? 1 : 0;
    process.stdout.write(
      `${errors.length > 0 ? "ERR " : "ok  "}${testCase.name}${
        errors.length > 0 ? `: ${errors.join(" | ")}` : ""
      }\n`,
    );
  }
} finally {
  await browser?.close();
  await stopServer(server);
}
process.stdout.write(`${cases.length} screenshots in ${outDir}, ${failures} with page errors\n`);
