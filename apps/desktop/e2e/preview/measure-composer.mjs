// Round 3 item 7 measurement: type Turkish text into the phone composer until its height cap,
// then keep typing. Counts the field's layout-property reads and style-attribute mutations while
// capped; the fix must stop rewriting the same blockSize/overflowY at the cap.
//
//   node e2e/preview/measure-composer.mjs --port 1445 --out ../../target/ds-batch11-fix3/composer
//
// The output JSON and PNG stay under the ignored root target/.

import { mkdir, writeFile } from "node:fs/promises";
import path from "node:path";
import { fileURLToPath } from "node:url";

import { chromium } from "playwright-core";

import { previewIds } from "./index.mjs";

const here = path.dirname(fileURLToPath(import.meta.url));
const argument = (name, fallback) => {
  const index = process.argv.indexOf(name);
  return index === -1 ? fallback : process.argv[index + 1];
};
const port = argument("--port", "1445");
const outDir = path.resolve(argument("--out", path.join(here, "../../../../target/ds-batch11-fix3/composer")));
const TOKYO = previewIds.space("tokyo");
const GENERAL = previewIds.channel("tokyo", "general");
const ROUTE = `/spaces/${TOKYO}/channels/${GENERAL}`;
const UA = "Mozilla/5.0 (Linux; Android 14; Pixel 7) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/120.0.0.0 Mobile Safari/537.36";
const TEXT = "İstanbul'da güzel bir gün; Çağrı, Şükrü, Ömer geldi. Şimdi görüşürüz ve yarın yine buluşuruz. ".repeat(2);
const MORE = " Bugün hava çok güzel, değil mi?";

await mkdir(outDir, { recursive: true });
const browser = await chromium.launch({ channel: "msedge", headless: true });
try {
  const context = await browser.newContext({
    viewport: { width: 393, height: 808 }, deviceScaleFactor: 2.75, isMobile: true, hasTouch: true,
    userAgent: UA, locale: "tr-TR", colorScheme: "light",
  });
  const page = await context.newPage();
  await page.addInitScript(() => {
    const state = { reads: 0, target: null };
    window.__composerLayout = state;
    const proto = Element.prototype;
    for (const prop of ["clientHeight", "scrollHeight", "offsetHeight", "clientWidth", "scrollWidth"]) {
      const descriptor = Object.getOwnPropertyDescriptor(proto, prop);
      if (!descriptor?.get) continue;
      Object.defineProperty(proto, prop, {
        configurable: true,
        get() {
          if (this === state.target) state.reads += 1;
          return descriptor.get.call(this);
        },
      });
    }
  });
  await page.goto(`http://127.0.0.1:${port}/?scenario=default&route=${encodeURIComponent(ROUTE)}&look=sky-light&locale=tr&quality=full&chatMode=spaces`);
  await page.waitForSelector("textarea:visible", { timeout: 20_000 });
  await page.evaluate(() => document.fonts.ready);
  await page.waitForTimeout(1_000);
  const input = page.locator("textarea:visible").first();
  await input.fill("");
  const bar = page.locator('[data-scope="composer"][data-part="bar"]:visible').first();
  const row = await bar.evaluate((element) => {
    const [add, emoji, send] = element.querySelectorAll("button");
    const field = element.querySelector("textarea").getBoundingClientRect();
    return {
      buttons: element.querySelectorAll("button").length,
      add: add.getAttribute("aria-haspopup"),
      emoji: emoji.dataset.action,
      send: send.dataset.part,
      sendHeight: send.getBoundingClientRect().height,
      fieldHeight: field.height,
      fieldWidth: field.width,
      barWidth: element.clientWidth,
      overflow: element.scrollWidth - element.clientWidth,
    };
  });
  if (row.buttons !== 3 || row.add !== "menu" || row.emoji !== "emoji" || row.send !== "send" ||
      Math.abs(row.sendHeight - row.fieldHeight) > 1 || row.fieldWidth < row.barWidth / 2 || row.overflow > 1) {
    throw new Error(`Crowded phone composer: ${JSON.stringify(row)}`);
  }
  await page.evaluate(() => {
    window.__composerLayout.target = document.querySelector("textarea");
    window.__composerLayout.reads = 0;
  });
  const client = await context.newCDPSession(page);
  await client.send("Performance.enable");
  const metric = async () => Object.fromEntries((await client.send("Performance.getMetrics")).metrics.map((row) => [row.name, row.value]));

  const before = await metric();
  await input.click();
  await input.pressSequentially(TEXT, { delay: 20 });
  await page.waitForTimeout(200);
  const after = await metric();
  const first = await page.evaluate(() => {
    const el = document.querySelector("textarea");
    const css = getComputedStyle(el);
    return {
      valueLength: el.value.length,
      blockSize: css.blockSize,
      maxBlockSize: css.maxBlockSize,
      overflowY: css.overflowY,
      clientHeight: el.clientHeight,
      scrollHeight: el.scrollHeight,
      reads: window.__composerLayout.reads,
      clipped: el.scrollHeight > el.clientHeight + 1 && css.overflowY === "hidden",
    };
  });
  if (parseFloat(first.blockSize) < parseFloat(first.maxBlockSize) - 0.5) {
    throw new Error(`the composer did not reach its cap: ${first.blockSize} of ${first.maxBlockSize}`);
  }

  await page.evaluate(() => {
    window.__composerStyleMutations = 0;
    window.__composerStyleObserver?.disconnect();
    window.__composerStyleObserver = new MutationObserver((records) => {
      window.__composerStyleMutations += records.length;
    });
    const el = document.querySelector("textarea");
    window.__composerStyleObserver.observe(el, { attributes: true, attributeFilter: ["style"] });
    window.__composerLayout.reads = 0;
  });
  const cappedBefore = await metric();
  await input.pressSequentially(MORE, { delay: 20 });
  await page.waitForTimeout(200);
  const cappedAfter = await metric();
  const capped = await page.evaluate(() => {
    const el = document.querySelector("textarea");
    const css = getComputedStyle(el);
    window.__composerStyleObserver?.disconnect();
    return {
      valueLength: el.value.length,
      blockSize: css.blockSize,
      maxBlockSize: css.maxBlockSize,
      overflowY: css.overflowY,
      clientHeight: el.clientHeight,
      scrollHeight: el.scrollHeight,
      reads: window.__composerLayout.reads,
      styleMutations: window.__composerStyleMutations,
      clipped: el.scrollHeight > el.clientHeight + 1 && css.overflowY === "hidden",
    };
  });
  const screenshot = path.join(outDir, "composer-tr-cap.png");
  await page.screenshot({ path: screenshot });
  const result = {
    row,
    textLength: TEXT.length,
    moreLength: MORE.length,
    initial: {
      layoutCount: after.LayoutCount - before.LayoutCount,
      recalcStyleCount: after.RecalcStyleCount - before.RecalcStyleCount,
      layoutDurationMs: +((after.LayoutDuration - before.LayoutDuration) * 1000).toFixed(1),
      ...first,
    },
    capped: {
      layoutCount: cappedAfter.LayoutCount - cappedBefore.LayoutCount,
      recalcStyleCount: cappedAfter.RecalcStyleCount - cappedBefore.RecalcStyleCount,
      layoutDurationMs: +((cappedAfter.LayoutDuration - cappedBefore.LayoutDuration) * 1000).toFixed(1),
      ...capped,
    },
    screenshot,
  };
  await writeFile(path.join(outDir, "result.json"), JSON.stringify(result, null, 2));
  process.stdout.write(`${JSON.stringify(result, null, 2)}\n`);
  if (capped.styleMutations !== 0) throw new Error(`the capped composer rewrote its style ${capped.styleMutations} times`);
  // Exercise the actual sheet after the typing measurement, with the draft still present.
  await bar.locator('[data-part="leading"] button').click();
  for (const id of ["my-yapps", "yapp-catalog", "recent-yapps"]) {
    const item = page.locator(`[data-mobile-menu-row="${id}"]`);
    await item.locator("svg").waitFor({ state: "visible" });
    if (!(await item.innerText()).trim()) throw new Error(`Missing label for ${id}`);
  }
  await page.locator('[data-mobile-menu-row="recent-yapps"]').click();
  await page.locator('[data-scope="webxdc-sessions"]:visible').first().waitFor();
  if (await input.inputValue() !== TEXT + MORE) throw new Error("Opening recent Yapps changed the draft");
  await context.close();
} finally {
  await browser.close();
}
