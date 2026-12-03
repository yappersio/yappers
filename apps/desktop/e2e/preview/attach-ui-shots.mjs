// Screenshots of a message with a caption, a link and files (the caption above the files, the
// link's preview card), in every look, from a running preview server:
//
//   npm run dev:preview -- --port 1447
//   node e2e/preview/attach-ui-shots.mjs --port 1447 --out attach-ui/after [--look sky-light,...]
//
// Opens the `message-body` world's #message-lab channel and Elif's conversation, whose newest
// messages are those captions (fixtures/message-body.mjs), waits for their pictures, and shoots
// the newest two message groups into e2e/preview/out/<out>/<look>--<route>.png.

import { mkdir } from "node:fs/promises";
import path from "node:path";
import { fileURLToPath } from "node:url";

import { chromium } from "playwright-core";

import { launchBundledChromium } from "../visual/compare.mjs";
import { previewIds } from "./index.mjs";

const here = path.dirname(fileURLToPath(import.meta.url));
const LOOKS = [
  "sky-light", "sky-dark", "night-dark", "lens-light", "lens-dark", "horizon-dark",
  "pixel-light", "pixel-dark", "relay-dark", "terminal-dark",
];

function option(name, fallback) {
  const index = process.argv.indexOf(`--${name}`);
  return index === -1 ? fallback : process.argv[index + 1];
}

const port = Number(option("port", "1447"));
const out = path.join(here, "out", option("out", "attach-ui/after"));
const looks = option("look", LOOKS.join(",")).split(",");
const routes = {
  space: `/spaces/${previewIds.space("tokyo")}/channels/${previewIds.channel("tokyo", "message-lab")}`,
  dm: `/messages/classic/${previewIds.account("elif")}`,
};

async function browser() {
  try { return await chromium.launch({ channel: "msedge", headless: true }); }
  catch { return (await launchBundledChromium()).browser; }
}

await mkdir(out, { recursive: true });
const engine = await browser();
try {
  for (const look of looks) {
    for (const [key, route] of Object.entries(routes)) {
      const context = await engine.newContext({
        viewport: { width: 1440, height: 1300 },
        colorScheme: look.endsWith("light") ? "light" : "dark",
      });
      const page = await context.newPage();
      const query = new URLSearchParams({ scenario: "message-body", route, look, locale: "en", quality: "full" });
      await page.goto(`http://127.0.0.1:${port}/?${query}`);
      await page.waitForFunction(() => window.__HUB_PREVIEW__?.ready !== undefined, null, { timeout: 60_000 });
      await page.evaluate(() => window.__HUB_PREVIEW__.ready);
      await page.waitForTimeout(2_000);
      // The newest two rows: the caption over a picture (received), then over a file (sent).
      const rows = page.locator("article.hub-scope-message-row.hub-part-row");
      const count = await rows.count();
      const first = rows.nth(Math.max(0, count - 2));
      await first.evaluate((row) => row.scrollIntoView({ block: "start" }));
      await page.waitForTimeout(3_000);
      await first.evaluate((row) => row.scrollIntoView({ block: "start" }));
      await page.mouse.move(0, 0);
      await page.waitForTimeout(500);
      const a = await first.boundingBox();
      const b = await rows.last().boundingBox();
      const file = path.join(out, `${look}--${key}.png`);
      if (a === null || b === null) {
        await page.screenshot({ path: file });
      } else {
        const top = Math.max(0, a.y - 40);
        const bottom = Math.min(1300, b.y + b.height + 12);
        await page.screenshot({ path: file, clip: { x: Math.max(0, a.x - 16), y: top, width: Math.min(1440 - Math.max(0, a.x - 16), a.width + 32), height: bottom - top } });
      }
      console.log(`ok  ${file}`);
      await context.close();
    }
  }
} finally {
  await engine.close();
}
