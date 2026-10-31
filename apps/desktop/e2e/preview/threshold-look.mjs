// Headless Threshold geometry, static fidelity evidence and deterministic art sheet.
// Run against the mocked preview: node e2e/preview/threshold-look.mjs [port=1421] [out].
import { chromium } from "playwright-core";
import { mkdir, writeFile } from "node:fs/promises";
import { thresholdGeometry as geometry, injectGeometryFaults } from "./threshold-geometry.mjs";
import { collectHeaderBadges } from "./header-badge-audit.mjs";
import { BASE_TIME_MS, previewIds } from "./index.mjs";
import { installFidelityClock } from "./fidelity-page.mjs";

const port = Number(process.argv[2] ?? 1421);
if (!Number.isInteger(port) || port < 1 || port > 65535) throw new Error("Invalid preview port");
const root = process.argv[3] ?? "e2e/preview/out/threshold/latest";
const desktop = [[900, 640], [1024, 768], [1060, 720], [1280, 800],
  [1325, 900], [1366, 768], [1440, 900], [1920, 1080]];
const phones = [[320, 760], [360, 800], [375, 812], [390, 844], [430, 932]];
const mobileAgent = "Mozilla/5.0 (Linux; Android 14; Pixel 8) AppleWebKit/537.36 " +
  "(KHTML, like Gecko) Chrome/126.0.0.0 Mobile Safari/537.36";
const browser = await chromium.launch({ channel: "msedge", headless: true });
const results = [], errors = [];
await mkdir(root, { recursive: true });

async function settle(page) {
  await page.waitForFunction(() => window.__HUB_PREVIEW__?.ready);
  await page.evaluate(() => window.__HUB_PREVIEW__.ready);
  await page.waitForFunction(async () => {
    const { packKitsStore } = await import("/src/shared/theme/packRegistry.ts");
    return !!packKitsStore.getState().decor.terminal;
  });
  await page.evaluate(() => document.fonts.ready);
  await page.evaluate(() => window.__HUB_PREVIEW__.backend.tick());
  await page.waitForTimeout(700);
  await page.evaluate(() => window.__FID__.settleMedia());
}

async function capture(locale, width, height, state, phone) {
  const context = await browser.newContext({ viewport: { width, height }, deviceScaleFactor: 2,
    reducedMotion: "reduce", ...(phone ? { isMobile: true, hasTouch: true,
      userAgent: mobileAgent } : {}) });
  await context.addInitScript(installFidelityClock,
    { manual: false, epochMs: BASE_TIME_MS, seed: 12345, holdIntervals: true });
  const page = await context.newPage();
  page.on("pageerror", error => errors.push(error.message));
  const scenario = `mockup-terminal-${state === "voice" ? "voice" : "chat"}`;
  await page.goto(`http://127.0.0.1:${port}/?` + new URLSearchParams({
    look: "terminal-dark", locale, scenario, chatMode: "spaces", run: "none",
  }));
  await settle(page);
  if (state === "phone-list") {
    await page.locator('[data-mobile-action="left"]').click();
    await page.waitForTimeout(350);
  }
  if (state === "chat" && width === 1440 && locale === "en") {
    results.push({ faults: await injectGeometryFaults(page, geometry) });
    const badge = page.locator('header [data-scope="badge"][data-part="root"]').first();
    const old = await badge.getAttribute("style");
    await badge.evaluate(node => Object.assign(node.style, {
      position: "fixed", left: "600px", top: "20px", width: "32px", height: "32px",
    }));
    if (!(await page.evaluate(collectHeaderBadges)).issues.some(issue =>
      issue.kind === "badge-outside-frame")) errors.push("missed injected badge escape");
    await badge.evaluate((node, style) => style === null ? node.removeAttribute("style") :
      node.setAttribute("style", style), old);
    const input = page.locator('.hub-scope-composer textarea');
    const before = await input.boundingBox();
    await input.focus();
    const cursor = await page.locator('.hub-scope-composer.hub-part-control').evaluate(node => {
      const css = getComputedStyle(node, '::after');
      return [css.content, css.width, css.height];
    });
    if (cursor.join() !== '"",6px,16px') errors.push("missing block cursor");
    if (JSON.stringify(before) !== JSON.stringify(await input.boundingBox()))
      errors.push("composer focus moved the field");
    await page.locator('.hub-scope-composer.hub-part-root').screenshot({
      path: `${root}/composer-focus@2x.png`, animations: "allow",
    });
    await input.evaluate(node => node.blur());
  }
  if (locale === "en" && ((state === "voice" && width === 900) ||
    (state === "phone-list" && width === 320))) {
    results.push({ faults: await injectGeometryFaults(page, geometry) });
  }
  const name = `${state}-${locale}-${width}x${height}@2x.png`;
  results.push({ name, ...await page.evaluate(geometry) });
  await page.screenshot({ path: `${root}/${name}`, animations: "allow", caret: "hide" });
  if (state === "chat" && [1024, 1440].includes(width)) {
    const trigger = page.locator('[data-scope="channel-header"][data-tool="members"] button');
    const before = await page.locator('[data-scope="shell"][data-region="stage"]').boundingBox();
    await trigger.click();
    await page.waitForTimeout(350);
    if (width === 1024) await page.keyboard.press("Escape");
    else await trigger.click();
    await page.waitForTimeout(350);
    const after = await page.locator('[data-scope="shell"][data-region="stage"]').boundingBox();
    if (JSON.stringify(before) !== JSON.stringify(after)) errors.push("context did not restore stage");
    if (width === 1024) {
      await trigger.click();
      await page.waitForTimeout(350);
      const overlay = await page.locator('[data-scope="shell"][data-region="stage"]').boundingBox();
      if (JSON.stringify(before) !== JSON.stringify(overlay)) errors.push("overlay reflowed stage");
      results.push({ name: `context-${locale}`, ...await page.evaluate(geometry) });
      if (locale === "en") results.push({ faults: await injectGeometryFaults(page, geometry) });
      await page.screenshot({ path: `${root}/context-${locale}-1024@2x.png`, animations: "allow", caret: "hide" });
    }
  }
  if (phone && state === "phone-chat" && width === 390) {
    await page.locator('[data-mobile-action="right"]').click();
    await page.waitForTimeout(350);
    await page.screenshot({ path: `${root}/phone-members-${locale}@2x.png`, animations: "allow", caret: "hide" });
    await page.keyboard.press("Escape");
  }
  await context.close();
}

async function captureSwitcher() {
  const context = await browser.newContext({ viewport: { width: 1440, height: 900 },
    deviceScaleFactor: 2, reducedMotion: "reduce" });
  await context.addInitScript(installFidelityClock,
    { manual: false, epochMs: BASE_TIME_MS, seed: 12345, holdIntervals: true });
  const page = await context.newPage();
  const space = previewIds.space("dock-180");
  const route = `/spaces/${space}/channels/${previewIds.channel("dock-180", "late-night")}`;
  await page.goto(`http://127.0.0.1:${port}/?` + new URLSearchParams({
    look: "night-dark", scenario: "dock-200", route, locale: "en", run: "none",
  }));
  await page.waitForFunction(() => window.__HUB_PREVIEW__?.ready);
  await page.evaluate(() => window.__HUB_PREVIEW__.ready);
  await page.waitForFunction(() => document.querySelectorAll('[data-switcher-item]').length >= 200);
  await page.evaluate(() => window.__HUB_PREVIEW__.setLook("terminal-dark"));
  await settle(page);
  const selector = '[data-region="switcher"] [data-scroller]';
  const list = page.locator(selector);
  const current = await list.evaluate(node => {
    const box = node.getBoundingClientRect();
    const item = node.querySelector('[aria-current="page"]')?.getBoundingClientRect();
    return item && item.left >= box.left - 1 && item.right <= box.right + 1;
  });
  if (!current) errors.push("look switch did not reveal current Space");
  const before = await list.evaluate(node => node.scrollLeft), box = await list.boundingBox();
  const header = await page.locator('header[data-region="banner"]').boundingBox();
  await page.mouse.move(box.x + 8, header.y + 2);
  await page.mouse.wheel(0, -137);
  await page.waitForFunction(({ selector, before }) =>
    document.querySelector(selector).scrollLeft !== before, { selector, before });
  const state = await list.evaluate(node => {
    const bounds = node.getBoundingClientRect();
    const cut = [...node.children].filter(child => {
      const b = child.getBoundingClientRect();
      return b.right > bounds.left && b.left < bounds.right &&
        (b.left < bounds.left - .5 || b.right > bounds.right + .5);
    });
    return { before: node.hasAttribute("data-scroll-before"),
      after: node.hasAttribute("data-scroll-after"), mask: getComputedStyle(node).maskImage,
      cutCount: cut.length, cutHidden: cut.length > 0 && cut.every(child =>
        child.hasAttribute("data-partial") &&
        getComputedStyle(child).opacity === "0"), scroll: node.scrollLeft };
  });
  if (!state.before || !state.after || state.mask === "none" || !state.cutHidden)
    errors.push("look switch lost dock edges or whole-item clipping");
  results.push({ name: "look-switch-200@2x.png", current, ...state,
    ...await page.evaluate(geometry) });
  await page.screenshot({ path: `${root}/look-switch-200@2x.png`, caret: "hide" });
  await context.close();
}

try {
  await captureSwitcher();
  for (const locale of ["en", "tr"]) {
    for (const [width, height] of desktop) for (const state of ["chat", "voice"])
      await capture(locale, width, height, state, false);
    for (const [width, height] of phones) for (const state of ["phone-list", "phone-chat"])
      await capture(locale, width, height, state, true);
  }
  const page = await browser.newPage({ viewport: { width: 1440, height: 900 }, deviceScaleFactor: 2 });
  await page.goto(`http://127.0.0.1:${port}/?look=terminal-dark&scenario=empty&locale=en`);
  await page.waitForFunction(() => window.__HUB_PREVIEW__?.ready);
  await page.evaluate(() => window.__HUB_PREVIEW__.ready);
  await page.evaluate(async () => {
    const { PlanetAtlas } = await import("/src/shared/experiences/terminal/art/planets.ts");
    const ids = Array.from({ length: 48 }, (_, i) => `threshold-space-${i}`);
    const marks = new PlanetAtlas().dock(ids);
    document.body.innerHTML = `<style>body{margin:0;background:var(--hub-bg-window);color:var(--hub-text-primary);
      font:14px system-ui;padding:40px 80px}h1{font-size:24px;margin:0 0 24px}
      main{display:grid;grid-template-columns:repeat(8,1fr);gap:12px}
      figure{margin:0;height:116px;display:grid;place-items:center;border:1px solid var(--hub-line-subtle)}
      svg{width:64px;height:64px}figcaption{font:11px Consolas,monospace;color:var(--hub-text-secondary)}</style>
      <h1>Threshold \u00b7 E\u015fik \u2014 48 generated Space marks</h1><main>` +
      [...marks].map(([id, mark]) => `<figure><svg viewBox="0 0 32 32"
        shape-rendering="crispEdges"><path fill="currentColor" d="${mark.path}"/></svg>
        <figcaption>${id}</figcaption></figure>`).join("") + "</main>";
  });
  await page.screenshot({ path: `${root}/48-marks@2x.png` });
  await page.close();
  await writeFile(`${root}/geometry.json`, JSON.stringify({ results, errors }, null, 2));
  const issues = results.reduce((count, result) => count + (result.issues?.length ?? 0), errors.length);
  console.log(JSON.stringify({ states: results.filter(result => result.name?.endsWith(".png")).length,
    checks: results.filter(result => result.issues).length,
    injectedFaultTypes: new Set(results.flatMap(result => result.faults ?? [])).size + 1, issues }));
  if (issues) process.exitCode = 1;
} finally { await browser.close(); }
