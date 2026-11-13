// Round 3 item 1 proof: a focused tiled window's own resize corner must receive the pointer
// and resize the window, not sit under the window frame or its composer.
//
//   node e2e/preview/focused-corner.mjs --port 1445 --out ../../target/ds-batch11-fix3/focused-corner
//
// The output JSON and PNGs stay under the ignored root target/.

import { mkdir, writeFile } from "node:fs/promises";
import path from "node:path";
import { fileURLToPath } from "node:url";

import { chromium } from "playwright-core";

const here = path.dirname(fileURLToPath(import.meta.url));
const argument = (name, fallback) => {
  const index = process.argv.indexOf(name);
  return index === -1 ? fallback : process.argv[index + 1];
};
const port = argument("--port", "1445");
const outDir = path.resolve(argument("--out", path.join(here, "../../../../target/ds-batch11-fix3/focused-corner")));
const scenario = "workspaces-six-channels";

async function launchBrowser() {
  try {
    return await chromium.launch({ channel: "msedge", headless: true });
  } catch {
    const { launchBundledChromium } = await import("../visual/compare.mjs");
    return (await launchBundledChromium()).browser;
  }
}

await mkdir(outDir, { recursive: true });
const browser = await launchBrowser();
try {
  const page = await browser.newPage({ viewport: { width: 1440, height: 900 } });
  await page.goto(`http://127.0.0.1:${port}/?scenario=${scenario}&route=%2Fworkspaces&look=sky-light&locale=en&quality=full`);
  await page.waitForFunction(() => document.querySelectorAll("[data-workspace-window]").length >= 6, null, { timeout: 20_000 });
  await page.waitForTimeout(800);

  const window = page.locator("[data-workspace-window]").first();
  const windowId = await window.getAttribute("data-workspace-window");
  await window.locator("[data-workspace-grip]").click();
  await page.waitForTimeout(300);
  const corner = page.locator(".workspace-corner.is-focused.is-se").first();
  if (await corner.count() === 0) throw new Error("the focused window has no is-se corner");
  const cornerBox = await corner.boundingBox();
  const before = await window.boundingBox();
  if (cornerBox === null || before === null) throw new Error("no corner or window box");
  const center = { x: cornerBox.x + cornerBox.width / 2, y: cornerBox.y + cornerBox.height / 2 };
  const hit = await page.evaluate(({ x, y }) => {
    const element = document.elementFromPoint(x, y);
    return element === null ? null : {
      tag: element.tagName.toLowerCase(),
      className: typeof element.className === "string" ? element.className : "",
      isCorner: element.classList.contains("workspace-corner"),
    };
  }, center);

  await page.screenshot({ path: path.join(outDir, "focused-before.png") });
  await page.mouse.move(center.x, center.y);
  await page.waitForTimeout(150);
  await page.screenshot({ path: path.join(outDir, "focused-corner-hover.png") });
  await page.mouse.down();
  await page.mouse.move(center.x + 50, center.y + 40, { steps: 6 });
  await page.mouse.up();
  await page.waitForTimeout(500);
  const after = await window.boundingBox();
  await page.screenshot({ path: path.join(outDir, "focused-after.png") });
  if (after === null) throw new Error("the window disappeared after the drag");
  const resized = after.width > before.width + 20 && after.height > before.height + 10;
  const moved = Math.abs(after.x - before.x) > 1 || Math.abs(after.y - before.y) > 1;
  const result = {
    windowId,
    corner: await corner.getAttribute("aria-label"),
    cornerZ: await corner.evaluate((element) => getComputedStyle(element).zIndex),
    hit,
    before,
    after,
    resized,
    moved,
    screenshots: ["focused-before.png", "focused-corner-hover.png", "focused-after.png"].map((name) => path.join(outDir, name)),
  };
  await writeFile(path.join(outDir, "result.json"), JSON.stringify(result, null, 2));
  process.stdout.write(`${JSON.stringify(result, null, 2)}\n`);
  if (hit === null || !hit.isCorner) {
    throw new Error(`the focused corner is covered by ${hit?.tag ?? "nothing"} ${hit?.className ?? ""}`);
  }
  if (!resized || moved) throw new Error("the pointer drag did not resize the focused window in place");
} finally {
  await browser.close();
}
