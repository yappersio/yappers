// Parent-run P4 regression. Uses a running local dev-preview server; starts no server/build/network service.
// node e2e/preview/scene-parking.mjs --run --port 1492 [--renderer development|production] [--look all] [--locale en]
import assert from "node:assert/strict";
import fs from "node:fs/promises";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { chromium } from "playwright-core";
import { previewIds } from "./index.mjs";

if (!process.argv.includes("--run")) throw new Error("Parent authorization and --run are required.");
const arg = (name, fallback) => { const at = process.argv.indexOf(name); return at < 0 ? fallback : process.argv[at + 1]; };
const port = Number(arg("--port", "1492"));
if (!Number.isInteger(port) || port < 1 || port > 65535) throw new Error("Invalid local port");
const look = arg("--look", "all");
const locale = arg("--locale", "en");
const rendererMode = arg("--renderer", "development");
if (!["en", "tr"].includes(locale)) throw new Error("Invalid locale");
if (!["development", "production"].includes(rendererMode)) throw new Error("Invalid renderer mode");
const allLooks = ["sky-light", "night-dark", "lens-light", "horizon-dark", "pixel-light", "relay-dark", "sky-dark", "lens-dark", "pixel-dark"];
const looks = look === "all" ? allLooks : [look];
if (looks.some((value) => !allLooks.includes(value))) throw new Error("Unknown look");
const desktop = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "../..");
const root = path.resolve(desktop, "../..");
const evidence = path.join(root, "target/evidence/batch-3/perf/rank4");
const output = path.resolve(evidence, arg("--out", `runs/${new Date().toISOString().replace(/[:.]/gu, "-")}`));
if (!output.startsWith(evidence + path.sep)) throw new Error("Output must stay within P4 evidence");
await fs.mkdir(path.dirname(output), { recursive: true });
await fs.mkdir(output); // Preserve every previous raw run; never overwrite an existing output directory.
const profiles = await fs.mkdtemp(path.join(output, "edge-profile-"));
const context = await chromium.launchPersistentContext(profiles, { channel: "msedge", headless: true,
  viewport: { width: 1060, height: 720 }, deviceScaleFactor: 1.25, locale: locale === "tr" ? "tr-TR" : "en-US" });
await context.routeWebSocket(/.*/, () => undefined);
await context.route("**/*", (route) => {
  const url = new URL(route.request().url());
  return ["localhost", "127.0.0.1", "[::1]"].includes(url.hostname) || ["data:", "blob:"].includes(url.protocol)
    ? route.continue() : route.abort();
});
const results = [];
let activePage = null;
let activeLook = null;
let activePhase = null;
let activeErrors = [];
const settle = async (page) => { await page.evaluate(() => new Promise((resolve) => requestAnimationFrame(() => requestAnimationFrame(resolve)))); await page.waitForTimeout(50); };
const rowsFor = (value, identity) => value.regions.filter((row) => row.key.startsWith(`${identity}:`));
async function checkpoint(look, phase, value) {
  activePhase = phase;
  await fs.writeFile(path.join(output, `${look}-${locale}-${rendererMode}-${phase}.json`), JSON.stringify(value, null, 2));
  return value;
}
function live(row, expected) {
  assert.equal(row.metric.layout - row.metric.layoutCleanup, expected, `${row.key} layout live`);
  assert.equal(row.metric.passive - row.metric.passiveCleanup, expected, `${row.key} passive live`);
  assert.equal(row.metric.refs - row.metric.refCleanup, expected, `${row.key} refs live`);
}
function exactEffects(row, setups, cleanups) {
  for (const [setup, cleanup] of [["layout", "layoutCleanup"], ["passive", "passiveCleanup"], ["refs", "refCleanup"]]) {
    assert.equal(row.metric[setup], setups, `${row.key} exact ${setup} setup`);
    assert.equal(row.metric[cleanup], cleanups, `${row.key} exact ${setup} cleanup`);
  }
}
function physical(rows, parked) {
  assert.equal(rows.length, 5);
  for (const row of rows) {
    assert.equal(row.connected, true, `${row.key} connected`);
    assert.equal(row.parked, parked, `${row.key} parking parent`);
    assert.equal(row.inlineDisplay, "", `${row.key} no React host display override`);
    assert.notEqual(row.display, "none", `${row.key} host display`);
    assert.equal(row.contentVisibility, "hidden");
    assert.equal(row.inert, true);
    assert.equal(row.ariaHidden, "true");
    assert.equal(row.nativeHidden, false);
    assert.equal(row.bounds, "warm", `${row.key} actual regional bounds`);
    assert.ok(row.width > 0 && row.height > 0, `${row.key} sized region`);
  }
}

async function fixture(page, look) {
  await page.goto(`http://127.0.0.1:${port}/?scenario=gallery-scene-parking&look=${look}&locale=${locale}&quality=full`);
  await page.waitForFunction(() => window.__SCENE_PARKING_FIXTURE__?.ready &&
    window.__SCENE_PARKING_FIXTURE__.snapshot().regions.length === 15 &&
    window.__SCENE_PARKING_FIXTURE__.snapshot().regions.every((row) => row.bounds === "warm"), null, { timeout: 15000 });
  await settle(page);
  const renderer = await page.evaluate(() => ({ version: window.__SCENE_PARKING_FIXTURE__.reactVersion,
    previewDevFlag: window.__SCENE_PARKING_FIXTURE__.development }));
  renderer.parentSuppliedMode = rendererMode;
  // A prodlike preview may force import.meta.env.DEV while shipping production React.
  // The explicit mode must match the parent's bundle proof; counters below verify that exact model.
  assert.equal(renderer.version, "19.2.7");
  const take = () => page.evaluate(() => window.__SCENE_PARKING_FIXTURE__.snapshot());
  const before = await checkpoint(look, "fixture-initial", await take());
  const initialSetups = rendererMode === "development" ? 2 : 1;
  for (const row of rowsFor(before, "fixture1:A")) { live(row, 1); exactEffects(row, initialSetups, initialSetups - 1); }
  for (const id of ["B", "C"]) for (const row of rowsFor(before, `fixture1:${id}`)) {
    live(row, 0); exactEffects(row, 0, 0);
  }
  physical(rowsFor(before, "fixture1:A"), false);
  physical(rowsFor(before, "fixture1:B"), true);
  await page.evaluate(() => window.__SCENE_PARKING_FIXTURE__.startMotion()); await settle(page);
  const moving = await checkpoint(look, "fixture-motion-busy", await take());
  for (const row of moving.regions.filter((entry) => /:(stage|stageHeader|context)$/u.test(entry.key))) {
    const initial = before.regions.find((entry) => entry.key === row.key);
    assert.equal(row.bounds, "warm");
    assert.equal(row.width, initial.width);
    assert.equal(row.height, initial.height);
  }
  await page.evaluate(() => window.__SCENE_PARKING_FIXTURE__.finishMotion());
  // A translation keeps the same layout dimensions throughout, without a forced resize delivery.
  await page.waitForFunction(() => window.__SCENE_PARKING_FIXTURE__.snapshot().regions.every((row) => row.bounds === "warm"));
  const settledBounds = await checkpoint(look, "fixture-motion-settled", await take());
  for (const row of settledBounds.regions) {
    const previous = before.regions.find((entry) => entry.key === row.key);
    assert.equal(row.width, previous.width); assert.equal(row.height, previous.height);
  }
  const input = page.getByRole("textbox", { name: "fixture1:A:stage", exact: true });
  await input.fill("retained draft");
  await page.getByRole("button", { name: "Increment fixture1:A:stage", exact: true }).click();
  await page.evaluate(() => {
    const scroll = document.querySelector('[data-parking-scroll="fixture1:A"]');
    scroll.scrollTop = 72; scroll.dispatchEvent(new Event("scroll"));
  });
  await page.evaluate(() => window.__SCENE_PARKING_FIXTURE__.select("B"));
  await settle(page);
  const hidden = await checkpoint(look, "fixture-B-visible", await take());
  physical(rowsFor(hidden, "fixture1:A"), true);
  physical(rowsFor(hidden, "fixture1:B"), false);
  for (const row of rowsFor(hidden, "fixture1:A")) { live(row, 0); exactEffects(row, initialSetups, initialSetups); }
  for (const row of rowsFor(hidden, "fixture1:B")) {
    live(row, 1); exactEffects(row, initialSetups, initialSetups - 1);
    const original = before.regions.find((entry) => entry.key === row.key);
    for (const field of ["host", "frame", "probe", "input"]) assert.equal(row[field], original[field], `${row.key} first reveal retained ${field}`);
  }
  assert.equal(await page.getByRole("textbox", { name: "fixture1:A:stage", exact: true }).count(), 0);
  assert.equal(await page.getByRole("dialog", { name: "Fixture modal branch" }).count(), 0);
  await page.evaluate(() => {
    document.querySelector('[data-parking-probe="fixture1:A:stage"] input').focus();
    document.dispatchEvent(new KeyboardEvent("keydown", { key: "F9", bubbles: true }));
    window.__SCENE_PARKING_FIXTURE__.resize();
  });
  assert.notEqual(await page.evaluate(() => document.activeElement?.getAttribute("aria-label")), "fixture1:A:stage");
  for (let tab = 0; tab < 12; tab++) {
    await page.keyboard.press("Tab");
    assert.equal(await page.evaluate(() => document.activeElement?.closest('[data-scene="fixture1:A"]') !== null), false);
  }
  await page.waitForTimeout(260);
  const paused = await checkpoint(look, "fixture-hidden-work", await take());
  for (const row of rowsFor(paused, "fixture1:A")) {
    const previous = hidden.regions.find((entry) => entry.key === row.key);
    assert.equal(row.metric.timer, previous.metric.timer, `${row.key} hidden timer`);
    assert.equal(row.metric.observer, previous.metric.observer, `${row.key} hidden observer`);
    assert.equal(row.metric.shortcut, previous.metric.shortcut, `${row.key} hidden shortcut`);
  }
  await page.evaluate(() => window.__SCENE_PARKING_FIXTURE__.select("A")); await settle(page);
  const revealed = await checkpoint(look, "fixture-A-revealed", await take());
  for (const row of rowsFor(revealed, "fixture1:A")) {
    const original = before.regions.find((entry) => entry.key === row.key);
    for (const field of ["host", "frame", "probe", "input"]) assert.equal(row[field], original[field], `${row.key} retained ${field}`);
    live(row, 1); exactEffects(row, initialSetups * 2, initialSetups * 2 - 1);
  }
  assert.equal(await input.inputValue(), "retained draft");
  assert.equal(await page.evaluate(() => document.querySelector('[data-parking-scroll="fixture1:A"]').scrollTop), 72);
  assert.equal(revealed.regions.find((row) => row.key === "fixture1:A:stage").clicks, "1");
  await page.evaluate(() => window.__SCENE_PARKING_FIXTURE__.select("D")); await settle(page);
  const evicted = await checkpoint(look, "fixture-C-evicted", await take()); assert.equal(evicted.regions.length, 15); assert.equal(rowsFor(evicted, "fixture1:C").length, 0);
  await page.evaluate(() => window.__SCENE_PARKING_FIXTURE__.revoke("B")); await settle(page);
  assert.equal(rowsFor(await take(), "fixture1:B").length, 0);
  await page.evaluate(() => window.__SCENE_PARKING_FIXTURE__.select("B")); await settle(page);
  assert.equal(rowsFor(await take(), "fixture1:B").length, 0);
  await page.evaluate(() => {
    window.__P4_OLD_NODES__ = [...document.querySelectorAll('[data-scene^="fixture1:"]')];
    window.__SCENE_PARKING_FIXTURE__.switchAccount();
  }); await settle(page);
  assert.equal(await page.evaluate(() => window.__P4_OLD_NODES__.every((node) => !node.isConnected)), true);
  const switched = await checkpoint(look, "fixture-account-switched", await take());
  assert.ok(switched.regions.every((row) => row.key.startsWith("fixture2:")));
  for (const [key, count] of Object.entries(switched.allMetrics)) if (key.startsWith("fixture1:")) {
    assert.equal(count.layout, count.layoutCleanup, `${key} evicted layout cleanup`);
    assert.equal(count.passive, count.passiveCleanup, `${key} evicted passive cleanup`);
    assert.equal(count.refs, count.refCleanup, `${key} evicted ref cleanup`);
  }
  await page.evaluate(() => window.__SCENE_PARKING_FIXTURE__.interrupt()); await settle(page);
  await page.evaluate(() => window.__SCENE_PARKING_FIXTURE__.abandon()); await settle(page);
  assert.equal((await take()).regions.some((row) => row.key.startsWith("abandoned:")), false);
  return { renderer, before, moving, settledBounds, hidden, paused, revealed, evicted, final: await take() };
}

async function product(page, look) {
  await page.goto(`http://127.0.0.1:${port}/?scenario=default&look=${look}&locale=${locale}&quality=full&route=/home`);
  await page.waitForFunction(() => window.__HUB_PREVIEW__ !== undefined, null, { timeout: 20000 });
  await page.evaluate(() => window.__HUB_PREVIEW__.ready);
  const channelKey = (space) => space === "istanbul" ? "genel" : "general";
  const route = (space) => `/spaces/${previewIds.space(space)}/channels/${previewIds.channel(space, channelKey(space))}`;
  const ready = async (space) => {
    const expected = { space: previewIds.space(space), channel: previewIds.channel(space, channelKey(space)), path: route(space) };
    await page.waitForFunction((expected) => {
      const hosts = [...document.querySelectorAll('[data-scope="space-scene"][data-part="host"][data-region="stage"]')];
      const active = hosts.find((host) => host.dataset.scene?.endsWith(`:${expected.space}`) &&
        host.parentElement?.dataset.part !== "parked-frame");
      const nav = [...document.querySelectorAll('[data-scope="space-scene"][data-part="host"][data-region="nav"]')]
        .find((host) => host.dataset.scene?.endsWith(`:${expected.space}`) && host.parentElement?.dataset.part !== "parked-frame");
      const selected = [...(nav?.querySelectorAll('[data-scope="channel-row"][data-part="root"][data-active]') ?? [])]
        .find((row) => row.dataset.spaceId === expected.space && row.dataset.channelId === expected.channel &&
          row.querySelector('[data-scope="channel-row"][data-part="link"][aria-current="page"]')?.getAttribute("href") === expected.path);
      if (selected === undefined) return false;
      const channel = active?.querySelector('[data-scope="space-channel"][data-part="root"]');
      return (channel?.dataset.phase === "ready" || channel?.dataset.phase === "empty") &&
        active.querySelector(".hub-skeleton-pulse") === null;
    }, expected, { timeout: 20000 });
    await page.waitForFunction(() => document.querySelector('[data-context-motion="busy"]') === null);
    await settle(page);
  };
  const navigate = async (space) => {
    activePhase = `product-navigate-${space}`;
    await page.evaluate((target) => window.__HUB_PREVIEW__.navigate(target), route(space));
    await ready(space);
  };
  const describe = async (space) => page.evaluate((spaceId) => {
    window.__P4_NODE_IDS__ ??= new WeakMap(); window.__P4_NEXT_ID__ ??= 1;
    const id = (node) => { if (node === null) return null; let value = window.__P4_NODE_IDS__.get(node);
      if (value === undefined) { value = window.__P4_NEXT_ID__++; window.__P4_NODE_IDS__.set(node, value); } return value; };
    const selectors = { navHeader: '.hub-scope-shell.hub-part-nav-header', nav: '.hub-scope-shell.hub-part-nav-content',
      stageHeader: '.hub-scope-shell.hub-part-stage-header', stage: '.hub-scope-shell.hub-part-stage-content',
      context: '.hub-scope-shell.hub-part-context-content' };
    const hosts = [...document.querySelectorAll('[data-scope="space-scene"][data-part="host"]')]
      .filter((host) => host.dataset.scene?.endsWith(`:${spaceId}`));
    return { locale: document.documentElement.lang, viewport: { width: innerWidth, height: innerHeight, dpr: devicePixelRatio },
      sheetLayerConnected: document.getElementById("hub-layer-sheet")?.isConnected === true,
      browserPath: location.pathname, // createMemoryRouter keeps product route state outside browser history.
      selectedChannelHrefs: hosts.filter((host) => host.dataset.region === "nav" && host.parentElement?.dataset.part !== "parked-frame")
        .flatMap((host) => [...host.querySelectorAll('[data-scope="channel-row"][data-part="link"][aria-current="page"]')].map((link) => link.getAttribute("href"))),
      scenes: new Set([...document.querySelectorAll('[data-scope="space-scene"][data-part="host"]')].map((host) => host.dataset.scene)).size,
      regions: hosts.map((host) => {
        const region = host.dataset.region;
        const frame = document.querySelector(`[data-scope="space-scene"][data-part="parked-frame"][data-scene="${host.dataset.scene}"][data-region="${region}"]`);
        const witness = frame?.closest(selectors[region]) ?? null;
        const rect = witness?.getBoundingClientRect();
        const style = witness === null ? null : getComputedStyle(witness);
        return { region, host: id(host), frame: id(frame), connected: host.isConnected,
          parked: host.parentElement === frame, hostDisplay: getComputedStyle(host).display, hostInline: host.style.display,
          parentScope: frame?.parentElement?.dataset.scope, parentPart: frame?.parentElement?.dataset.part,
          contentVisibility: frame === null ? null : getComputedStyle(frame).contentVisibility,
          inert: frame?.inert, ariaHidden: frame?.getAttribute("aria-hidden"), nativeHidden: frame?.hidden,
          bounds: frame?.dataset.bounds, cachedWidth: parseFloat(frame?.style.width ?? ""), cachedHeight: parseFloat(frame?.style.height ?? ""),
          witness: witness === null ? null : { part: witness.dataset.part, connected: witness.isConnected,
            display: style.display, width: rect.width, height: rect.height,
            clientWidth: witness.clientWidth, clientHeight: witness.clientHeight,
            contentWidth: Math.max(0, witness.clientWidth - parseFloat(style.paddingLeft) - parseFloat(style.paddingRight)),
            contentHeight: Math.max(0, witness.clientHeight - parseFloat(style.paddingTop) - parseFloat(style.paddingBottom)) },
          regionalActive: host.closest(selectors[region]) !== null };
      }) };
  }, previewIds.space(space));
  function assertRegions(value, allParked) {
    assert.equal(value.locale, locale); assert.equal(value.viewport.dpr, 1.25); assert.ok(value.scenes <= 3);
    assert.equal(value.regions.length, 5);
    const expectedParents = { navHeader: "nav-header-slot", nav: "nav-slot", stageHeader: "stage-header-slot", stage: "stage-content", context: "context-slot" };
    assert.deepEqual(value.regions.map((row) => row.region).sort(), Object.keys(expectedParents).sort());
    for (const row of value.regions) {
      assert.equal(row.connected, true, `${row.region} connected`); assert.notEqual(row.hostDisplay, "none"); assert.equal(row.hostInline, "");
      assert.equal(row.contentVisibility, "hidden"); assert.equal(row.inert, true); assert.equal(row.ariaHidden, "true"); assert.equal(row.nativeHidden, false);
      if (allParked) assert.equal(row.parked, true, `${row.region} hidden scene parked`);
      else if (row.region !== "context") {
        assert.equal(row.parked, false, `${row.region} active scene adopted`);
        assert.equal(row.regionalActive, true, `${row.region} active regional ancestry`);
      } else if (!row.parked) assert.equal(row.regionalActive, true, "active context regional ancestry");
      if (row.bounds === "warm") {
        assert.equal(row.parentPart, expectedParents[row.region], `${row.region} actual regional parent`);
        assert.equal(row.parentScope, "shell"); assert.ok(row.cachedWidth > 0 && row.cachedHeight > 0);
        assert.ok(row.witness?.connected && row.witness.width > 0 && row.witness.height > 0, `${row.region} actual sized witness`);
        assert.notEqual(row.witness.display, "contents", `${row.region} no display:contents geometry`);
        // ContentRect excludes padding/borders/scrollbar gutters; client dimensions round to integer CSS px.
        assert.ok(Math.abs(row.cachedWidth - row.witness.contentWidth) <= 0.5, `${row.region} cached content width`);
        assert.ok(Math.abs(row.cachedHeight - row.witness.contentHeight) <= 0.5, `${row.region} cached content height`);
      } else {
        assert.equal(row.bounds, "cold"); assert.equal(row.region, "context", "settled non-context region must be warm");
        assert.equal(row.cachedWidth, 0); assert.equal(row.cachedHeight, 0);
        assert.ok(row.witness === null || row.witness.display === "none" || row.witness.width === 0 || row.witness.height === 0,
          "closed context cold bounds must have an unavailable/zero witness");
        if (row.witness === null) assert.equal(row.parentPart, "parking-owner");
      }
    }
  }
  await navigate("istanbul"); await navigate("tokyo");
  const tokyoStage = `[data-scope="space-scene"][data-part="host"][data-region="stage"][data-scene$=":${previewIds.space("tokyo")}"]`;
  const tokyoStageHeader = `[data-scope="space-scene"][data-part="host"][data-region="stageHeader"][data-scene$=":${previewIds.space("tokyo")}"]`;
  const tokyoNavHeader = `[data-scope="space-scene"][data-part="host"][data-region="navHeader"][data-scene$=":${previewIds.space("tokyo")}"]`;
  await page.locator(tokyoStage).locator('[data-scope="message-row"][data-part="row"]:visible').first().waitFor({ state: "visible", timeout: 10000 });
  if (look === "horizon-dark") {
    // C18 intentionally docks the default Members panel at1060. Exercise the
    // original physical-overlay lease regression through a real user resize
    // that cannot fit, retaining every original host/bounds/state assertion.
    const resize = page.locator('#hub-shell-context [data-scope="sheet"][data-part="resize-handle"]');
    await resize.waitFor({state:"visible"});
    assert.equal(await resize.getAttribute("aria-valuemax"),"640");
    await resize.press("End");
    await page.waitForFunction(()=>document.querySelector('[data-scope="shell"][data-part="root"]')?.getAttribute("data-context")==="released" && document.querySelector("#hub-shell-context")===null);
    await ready("tokyo");
  }
  const composer = page.locator(tokyoStage).locator('[data-scope="space-composer"][data-part="root"] textarea:visible');
  assert.equal(await composer.count(), 1, "exact active Tokyo composer");
  await composer.fill("P4 retained composer draft");
  await page.evaluate((selector) => {
    const host = document.querySelector(selector);
    if (host?.parentElement?.dataset.part !== "adopt") throw new Error("Expected Tokyo stage is not adopted");
    const textarea = host.querySelector('[data-scope="space-composer"][data-part="root"] textarea');
    if (textarea === null || !textarea.checkVisibility()) throw new Error("Expected active Tokyo composer unavailable");
    window.__P4_REAL_COMPOSER__ = textarea;
    window.__P4_REAL_HOST__ = host;
    const viewport = window.__P4_REAL_HOST__.querySelector('[data-scope="timeline"][data-part="viewport"]');
    if (viewport === null || viewport.scrollHeight - viewport.clientHeight < 250) throw new Error("Real scrollable Tokyo timeline unavailable");
    window.__P4_REAL_SCROLL__ = viewport;
    viewport.scrollTop = viewport.scrollHeight - viewport.clientHeight - 200;
    viewport.dispatchEvent(new Event("scroll"));
  }, tokyoStage);
  await settle(page);
  const scrollBefore = await page.evaluate(() => { window.__P4_REAL_SCROLL_TOP__ = window.__P4_REAL_SCROLL__.scrollTop;
    return window.__P4_REAL_SCROLL_TOP__; });
  assert.ok(scrollBefore > 0);
  const initial = await checkpoint(look, "product-Tokyo-initial-five", await describe("tokyo"));
  assertRegions(initial, false);
  assert.equal(initial.sheetLayerConnected, true, "persistent physical sheet layer exists before first overlay opens");
  // Closed overlay context keeps the logical Adopt ref; its physical sheet body disappears.
  // Reopen/close/reopen proves the exact current lease can re-adopt the same connected host/frame.
  const membersName = await page.evaluate(() => window.__HUB_PREVIEW__.t("scopedSpaces.members"));
  const membersToggle = page.locator(tokyoStageHeader).getByRole("button", { name: membersName, exact: true });
  assert.equal(await membersToggle.getAttribute("aria-pressed"), "false");
  const contextFrame = `[data-scope="space-scene"][data-part="parked-frame"][data-region="context"][data-scene$=":${previewIds.space("tokyo")}"]`;
  const contextHost = `[data-scope="space-scene"][data-part="host"][data-region="context"][data-scene$=":${previewIds.space("tokyo")}"]`;
  const waitContext = async (open) => {
    await page.waitForFunction(({ open, contextFrame, contextHost }) => {
      const frame = document.querySelector(contextFrame), host = document.querySelector(contextHost);
      if (frame === null || host === null || !host.isConnected) return false;
      return open ? frame.dataset.bounds === "warm" && host.parentElement?.dataset.part === "adopt" &&
        host.closest('.hub-scope-shell.hub-part-context-content') !== null :
        frame.dataset.bounds === "cold" && host.parentElement === frame && frame.parentElement?.dataset.part === "parking-owner";
    }, { open, contextFrame, contextHost });
    await settle(page);
  };
  await waitContext(false);
  const contextClosed = await checkpoint(look, "product-context-initial-closed-five", await describe("tokyo"));
  assertRegions(contextClosed, false);
  await membersToggle.click(); await waitContext(true);
  const contextOpen = await checkpoint(look, "product-context-open-five", await describe("tokyo"));
  assertRegions(contextOpen, false);
  await page.locator('#hub-shell-context-overlay [data-scope="sheet"][data-part="close"]').click();
  await waitContext(false);
  const contextRemoved = await checkpoint(look, "product-context-physical-close-five", await describe("tokyo"));
  assertRegions(contextRemoved, false);
  await membersToggle.click(); await waitContext(true);
  const contextReopened = await checkpoint(look, "product-context-reopened-five", await describe("tokyo"));
  assertRegions(contextReopened, false);
  for (const value of [contextClosed, contextOpen, contextRemoved, contextReopened]) {
    for (const row of value.regions) {
      const original = initial.regions.find((entry) => entry.region === row.region);
      assert.equal(row.host, original.host, `${row.region} stable through physical context removal`);
      assert.equal(row.frame, original.frame, `${row.region} stable frame through physical context removal`);
    }
  }
  await page.locator('#hub-shell-context-overlay [data-scope="sheet"][data-part="close"]').click();
  await waitContext(false);
  await navigate("istanbul");
  const parked = await checkpoint(look, "product-Tokyo-parked-five", await describe("tokyo"));
  assertRegions(parked, true);
  await navigate("tokyo");
  const restored = await page.evaluate(() => ({ value: window.__P4_REAL_COMPOSER__.value,
    connected: window.__P4_REAL_COMPOSER__.isConnected,
    sameHost: window.__P4_REAL_COMPOSER__.closest('[data-scope="space-scene"][data-part="host"]') === window.__P4_REAL_HOST__,
    regionalStage: window.__P4_REAL_HOST__.closest('.hub-scope-shell.hub-part-stage-content') !== null,
    parked: window.__P4_REAL_HOST__.parentElement?.dataset.part === "parked-frame",
    sameScroll: window.__P4_REAL_SCROLL__.isConnected && window.__P4_REAL_HOST__.contains(window.__P4_REAL_SCROLL__),
    scroll: window.__P4_REAL_SCROLL__.scrollTop,
    scenes: new Set([...document.querySelectorAll('[data-scope="space-scene"][data-part="host"]')].map((host) => host.dataset.scene)).size }));
  await checkpoint(look, "product-restored-draft-scroll", restored);
  assert.equal(restored.value, "P4 retained composer draft"); assert.equal(restored.connected, true);
  assert.equal(restored.sameHost, true); assert.equal(restored.regionalStage, true); assert.equal(restored.parked, false);
  assert.equal(restored.sameScroll, true); assert.equal(restored.scroll, scrollBefore);
  assert.ok(restored.scenes <= 3);
  const revealed = await checkpoint(look, "product-Tokyo-revealed-five", await describe("tokyo"));
  assertRegions(revealed, false);
  for (const row of revealed.regions) {
    const old = initial.regions.find((entry) => entry.region === row.region);
    assert.equal(row.host, old.host); assert.equal(row.frame, old.frame);
  }
  // A real route-owned HubDialog opens/closes without transferring focus to a parked scene.
  const inviteName = await page.evaluate(() => window.__HUB_PREVIEW__.t("scopedSpaces.invitePeople"));
  const invite = page.locator(tokyoNavHeader).getByRole("button", { name: inviteName, exact: true }).first();
  await invite.evaluate((node) => { window.__P4_INVITE_OPENER__ = node; }); await invite.click();
  const dialog = page.locator('[data-scope="dialog"][data-part="content"][aria-modal="true"]');
  await dialog.waitFor({ state: "visible" }); await settle(page);
  const modalOpen = await page.evaluate(() => {
    const modal = document.querySelector('[data-scope="dialog"][data-part="content"][aria-modal="true"]');
    window.__P4_MODAL_FOCUS__ = document.activeElement; window.__P4_REAL_COMPOSER__.focus();
    return { realHubDialog: modal?.hasAttribute("data-invite-flow"), keepsFocus: modal?.contains(document.activeElement),
      unchangedFocus: document.activeElement === window.__P4_MODAL_FOCUS__ };
  });
  await checkpoint(look, "product-invite-modal-open", modalOpen);
  assert.equal(modalOpen.realHubDialog, true); assert.equal(modalOpen.keepsFocus, true); assert.equal(modalOpen.unchangedFocus, true);
  await dialog.locator('[data-scope="dialog"][data-part="close"]').click();
  await page.waitForFunction(() => document.activeElement === window.__P4_INVITE_OPENER__ &&
    document.querySelector('[data-scope="dialog"][data-part="root"]') === null);
  // The route-global create dialog remains live while scene adoption happens behind it.
  const createName = await page.evaluate(() => window.__HUB_PREVIEW__.t("shell.switcher.create"));
  const create = page.getByRole("button", { name: createName, exact: true }).first();
  await create.evaluate((node) => { window.__P4_CREATE_OPENER__ = node; }); await create.click();
  await dialog.waitFor({ state: "visible" }); await settle(page);
  await page.evaluate(() => { window.__P4_GLOBAL_MODAL_FOCUS__ = document.activeElement; });
  await navigate("istanbul"); await navigate("tokyo");
  const modalHandoff = await page.evaluate(() => ({ sameFocus: document.activeElement === window.__P4_GLOBAL_MODAL_FOCUS__,
    remainsInDialog: document.activeElement?.closest('[data-scope="dialog"][data-part="content"][aria-modal="true"]') !== null,
    composerConnected: window.__P4_REAL_COMPOSER__.isConnected, draft: window.__P4_REAL_COMPOSER__.value }));
  await checkpoint(look, "product-global-modal-scene-handoff", modalHandoff);
  assert.equal(modalHandoff.sameFocus, true); assert.equal(modalHandoff.remainsInDialog, true);
  assert.equal(modalHandoff.composerConnected, true); assert.equal(modalHandoff.draft, "P4 retained composer draft");
  await dialog.locator('[data-scope="dialog"][data-part="close"]').click();
  await page.waitForFunction(() => document.activeElement === window.__P4_CREATE_OPENER__ &&
    document.querySelector('[data-scope="dialog"][data-part="root"]') === null);
  const resized = [];
  for (const viewport of [{ width: 1767, height: 1034 }, { width: 1060, height: 720 }]) {
    await page.setViewportSize(viewport); await ready("tokyo");
    const current = await checkpoint(look, `product-resize-${viewport.width}`, await describe("tokyo"));
    assertRegions(current, false); assert.equal(current.viewport.width, viewport.width); assert.equal(current.viewport.height, viewport.height);
    const remembered = await page.evaluate(() => ({ connected: window.__P4_REAL_COMPOSER__.isConnected, draft: window.__P4_REAL_COMPOSER__.value }));
    assert.equal(remembered.connected, true); assert.equal(remembered.draft, "P4 retained composer draft"); resized.push(current);
  }
  await page.evaluate(({ first, final }) => { window.__HUB_PREVIEW__.navigate(first); window.__HUB_PREVIEW__.navigate(final); },
    { first: route("istanbul"), final: route("tokyo") });
  await ready("tokyo");
  const canceledRoute = await checkpoint(look, "product-canceled-route-final-five", await describe("tokyo"));
  assertRegions(canceledRoute, false);
  assert.equal(await page.evaluate(() => window.__P4_REAL_COMPOSER__.value), "P4 retained composer draft");
  await page.screenshot({ path: path.join(output, `${look}-${locale}-real-route.png`) });
  return { initial, contextClosed, contextOpen, contextRemoved, contextReopened,
    parked, restored, revealed, modalOpen, modalHandoff, resized, canceledRoute,
    limits: "Direct route cancellation, not portal filmstrip/C18. Revocation/account eviction are genuine production-helper fixture cases, not real backend authority changes." };
}

try {
  for (const look of looks) {
    const page = context.pages()[0] ?? await context.newPage();
    const errors = []; page.on("pageerror", (error) => errors.push(String(error)));
    activePage = page; activeLook = look; activeErrors = errors; activePhase = "fixture-entry";
    const lifecycle = await fixture(page, look);
    activePhase = "product-entry";
    const route = await product(page, look);
    assert.deepEqual(errors, [], `${look} page errors`);
    results.push({ look, locale, rendererMode, pass: true, lifecycle, route });
    await fs.writeFile(path.join(output, "result.json"), JSON.stringify({ pass: true, rendererMode, results,
      limits: "Parent-supplied renderer mode requires bundle proof; preview DEV flag is not React mode. Fixture geometry is isolated; real route verifies all five regions, draft/scroll, HubDialog handoff and resize. Direct route cancellation is not C18 travel. Native FPS and real backend authority transitions are separate." }, null, 2));
  }
} catch (error) {
  let failureDiagnostics = null;
  let captureError = null;
  // Preserve failing DOM and all page errors before the finally block closes the owned context.
  if (activePage !== null && !activePage.isClosed()) {
    try {
      failureDiagnostics = await activePage.evaluate(() => ({
        browserUrl: location.href, locale: document.documentElement.lang,
        selectedLinks: [...document.querySelectorAll('[data-scope="channel-row"][data-part="link"][aria-current="page"]')]
          .map((node) => ({ href: node.getAttribute("href"), text: node.textContent,
            host: node.closest('[data-scope="space-scene"][data-part="host"]')?.dataset.scene })),
        hosts: [...document.querySelectorAll('[data-scope="space-scene"][data-part="host"]')]
          .map((node) => ({ scene: node.dataset.scene, region: node.dataset.region, connected: node.isConnected,
            parentScope: node.parentElement?.dataset.scope, parentPart: node.parentElement?.dataset.part,
            display: getComputedStyle(node).display, phase: node.querySelector('[data-scope="space-channel"]')?.dataset.phase })),
        frames: [...document.querySelectorAll('[data-scope="space-scene"][data-part="parked-frame"]')]
          .map((node) => ({ scene: node.dataset.scene, region: node.dataset.region, bounds: node.dataset.bounds,
            width: node.style.width, height: node.style.height, connected: node.isConnected, inert: node.inert,
            ariaHidden: node.getAttribute("aria-hidden"), parentPart: node.parentElement?.dataset.part })),
        fixture: window.__SCENE_PARKING_FIXTURE__?.snapshot() ?? null,
      }));
      await fs.writeFile(path.join(output, "failure-dom.json"), JSON.stringify(failureDiagnostics, null, 2));
      await fs.writeFile(path.join(output, "failure-dom.html"), await activePage.content());
      await activePage.screenshot({ path: path.join(output, "failure-dom.png") });
    } catch (diagnosticError) { captureError = String(diagnosticError); }
  }
  await fs.writeFile(path.join(output, "result.json"), JSON.stringify({ pass: false, rendererMode, results,
    look: activeLook, phase: activePhase, pageErrors: activeErrors, failureDiagnostics, captureError,
    error: String(error), stack: error.stack }, null, 2));
  throw error;
} finally { await context.close(); }
