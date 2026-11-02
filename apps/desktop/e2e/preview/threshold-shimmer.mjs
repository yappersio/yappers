// Run against the local mocked preview: node e2e/preview/threshold-shimmer.mjs [port] [out].
import { chromium } from "playwright-core";
import assert from "node:assert/strict";
import { mkdir, writeFile } from "node:fs/promises";

const out = process.argv[3] ?? "e2e/preview/out/threshold/hover-dither";
await mkdir(out, { recursive: true });
const browser = await chromium.launch({ channel: "msedge", headless: true });
const context = await browser.newContext({ viewport: { width: 1440, height: 900 },
  deviceScaleFactor: 2, reducedMotion: "no-preference" });
const page = await context.newPage();
const animations = () => page.evaluate(() => document.getAnimations().filter(animation =>
  animation.animationName === "terminal-art-shimmer").length);
const reports = [];
try {
  await page.goto(`http://127.0.0.1:${process.argv[2] ?? 1431}/?` + new URLSearchParams({
    look: "terminal-dark", scenario: "mockup-terminal-chat", locale: "en", run: "none",
  }));
  await page.waitForFunction(() => window.__HUB_PREVIEW__?.ready);
  await page.evaluate(() => window.__HUB_PREVIEW__.ready);
  await page.evaluate(() => document.fonts.ready);
  await page.mouse.move(0, 0);
  const planet = page.locator('header .terminal-seed-art').nth(1);
  const avatar = page.locator('.hub-scope-message-group [data-source="generated"] .hub-part-image')
    .first();
  await planet.waitFor(); await avatar.waitFor();
  assert.equal(await animations(), 0, "idle animations");
  for (const [name, art] of [["planet", planet], ["avatar", avatar]]) {
    const button = art.locator('xpath=ancestor::*[self::button or self::a][1]');
    const before = await art.boundingBox();
    assert(await art.evaluate((node, name) => name === "planet" ?
      getComputedStyle(node).getPropertyValue("--terminal-art-mask") !== "" :
      getComputedStyle(node).maskImage !== "none",
    name), `${name} lost its seed mask`);
    await button.hover();
    assert.equal(await animations(), 1, `${name} hover`);
    const frames = await art.evaluate(node => {
      const animation = node.getAnimations({ subtree: true }).find(a =>
        a.animationName === "terminal-art-shimmer");
      animation.pause();
      return { frames: animation.effect.getKeyframes(), timing: animation.effect.getTiming(),
        easing: getComputedStyle(node, "::after").animationTimingFunction };
    });
    assert.equal(frames.timing.duration, 500);
    assert.equal(frames.easing, "steps(4)");
    assert(frames.frames.every(frame => Object.keys(frame).every(key =>
      ["offset", "computedOffset", "easing", "composite", "transform"].includes(key))));
    const images = [];
    for (let frame = 0; frame < 4; frame++) {
      await art.evaluate((node, time) => {
        node.getAnimations({ subtree: true }).find(a =>
          a.animationName === "terminal-art-shimmer").currentTime = time;
      }, frame * 125);
      images.push((await art.screenshot({ path: `${out}/${name}-${frame}@2x.png`,
        animations: "allow" })).toString("base64"));
    }
    assert(new Set(images).size >= 3, `${name} has fewer than three visible frames`);
    assert.deepEqual(await art.boundingBox(), before, `${name} layout moved`);
    await page.mouse.move(0, 0);
    assert.equal(await animations(), 0, `${name} pointer leave`);
    await page.keyboard.press("Tab"); await button.focus();
    assert.equal(await animations(), 1, `${name} keyboard focus`);
    await button.evaluate(node => node.blur());
    assert.equal(await animations(), 0, `${name} blur`);
    reports.push({ name, ...frames });
  }
  const cdp = await context.newCDPSession(page);
  for (const [name, value] of [["prefers-reduced-motion", "reduce"],
    ["prefers-reduced-transparency", "reduce"], ["forced-colors", "active"]]) {
    await cdp.send("Emulation.setEmulatedMedia", { features: [{ name, value }] });
    await avatar.locator('xpath=ancestor::button[1]').hover();
    assert.equal(await animations(), 0, name);
    await page.mouse.move(0, 0);
  }
  await cdp.send("Emulation.setEmulatedMedia", { features: [] });
  await page.evaluate(async () => {
    const { appearanceStore } = await import("/src/state/appearance/appearanceStore.ts");
    appearanceStore.getState().previewPatch({ motion: "reduced" });
  });
  await page.waitForFunction(() => document.documentElement.dataset.hubMotion === "reduced");
  await planet.locator('xpath=ancestor::button[1]').hover();
  assert.equal(await animations(), 0, "app reduced motion");
  await writeFile(`${out}/behaviour.json`, JSON.stringify(reports, null, 2));
  console.log("PASS: idle, hover, keyboard, blur, 4 frames, geometry, 4 reduced modes");
} finally { await browser.close(); }
