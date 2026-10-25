// Focused layout/motion regressions on isolated preview data; one run per source state.
import { chromium } from "playwright-core";
import { mkdir, writeFile } from "node:fs/promises";
import path from "node:path";
import { previewIds } from "./preview/index.mjs";
import { waitForMotionLockFree } from "./preview/motion.mjs";

const look = process.argv.find(argument => argument.startsWith("--look="))?.slice(7) ?? "night-dark";
const motionOnly = process.argv.includes("--motion-only");
const output = path.resolve("../../target/workspace-layout-motion", motionOnly ? look : ".");
const rowWidthOnly = process.argv.includes("--row-width");
await mkdir(output, { recursive: true });
await waitForMotionLockFree();
const browser = await chromium.launch({ executablePath: "C:/Program Files (x86)/Microsoft/Edge/Application/msedge.exe", headless: true });
const page = await browser.newPage({ viewport: { width: 1440, height: 900 } });
const checks = [], errors = [];
page.on("pageerror", error => errors.push(error.message));
const check = (name, pass) => { checks.push({ name, pass: Boolean(pass) }); if (!pass) throw new Error(name); };
const settle = () => page.waitForTimeout(320);
const box = id => page.locator(`[data-workspace-window="${id}"]`).boundingBox();
const grip = id => page.locator(`[data-workspace-grip="${id}"]`);
const near = (a, b) => Math.abs(a - b) < 1;
const between = (value, a, b) => value > Math.min(a, b) + 1 && value < Math.max(a, b) - 1;
const snapshot = () => page.evaluate(key => { const d = JSON.parse(localStorage.getItem(key)); return d.workspaces[d.activeWorkspaceId]; }, `hub.workspaces.v1.${encodeURIComponent(previewIds.localAccountId)}`);
const shot = name => page.screenshot({ path: path.join(output, name + ".png") });
async function reset() { await page.goto(`http://127.0.0.1:1460/?scenario=workspaces-three&look=${encodeURIComponent(look)}&locale=en&quality=full`); await page.locator('[data-destination="workspaces"] a').click(); await grip("window-3").waitFor(); await settle(); }

// Pause only real Workspace frames after their native animation has been installed.
async function armProbe() {
  await page.evaluate(() => {
    const native = Element.prototype.animate;
    window.__workspaceMotionProbe = { native, records: [] };
    Element.prototype.animate = function (...args) {
      const animation = native.apply(this, args);
      if (this.matches?.(".workspace-window,.workspace-material")) {
        const record = { element: this, animation, start: null };
        window.__workspaceMotionProbe.records.push(record);
        queueMicrotask(() => { if (animation.playState !== "idle") { record.start = animation.startTime; animation.pause(); animation.currentTime = 0; } });
      }
      return animation;
    };
  });
}
async function sample(progress) {
  return page.evaluate(progress => {
    const records = window.__workspaceMotionProbe.records.filter(r => r.element.isConnected && r.animation.playState !== "idle");
    records.forEach(({ animation }) => { animation.currentTime = Number(animation.effect.getTiming().duration) * progress; });
    const rect = node => { const b = node.getBoundingClientRect(); return { x: b.x, y: b.y, width: b.width, height: b.height, bottom: b.bottom }; };
    return { sharedTimeline: records.length >= 4 && records.every(r => r.animation.timeline === document.timeline), windows: [...document.querySelectorAll("[data-workspace-window]")].map(node => ({ id: node.dataset.workspaceWindow, ...rect(node), composerBottom: node.querySelector('[data-scope="composer"][data-part="bar"]')?.getBoundingClientRect().bottom })), glassUnscaled: records.filter(r => r.element.classList.contains("workspace-material")).every(r => r.animation.effect.getKeyframes().every(f => !String(f.transform).includes("scale"))) };
  }, progress);
}
async function finishProbe() {
  await page.evaluate(() => { const probe = window.__workspaceMotionProbe; Element.prototype.animate = probe.native; probe.records.forEach(r => { if (r.animation.playState !== "idle") r.animation.finish(); }); delete window.__workspaceMotionProbe; });
  await settle();
}

try {
  await reset();
  if (!rowWidthOnly) {
  const originalSmall = await box("window-2");
  await armProbe(); await grip("window-2").dblclick();
  const start = await sample(0), middle = await sample(.5);
  const first = start.windows.find(r => r.id === "window-2"), mid = middle.windows.find(r => r.id === "window-2");
  check("Growing frame begins at the actual previous width and height", near(first.width, originalSmall.width) && near(first.height, originalSmall.height));
  await shot("size-morph-midpoint");
  const end = await sample(.999), last = end.windows.find(r => r.id === "window-2");
  check("Width and height both interpolate through real intermediate geometry", between(mid.width, first.width, last.width) && between(mid.height, first.height, last.height));
  check("Composer edge moves with the panel instead of snapping", between(mid.composerBottom, first.composerBottom, last.composerBottom));
  check("Glass remains on an unscaled layer", middle.glassUnscaled);
  check("Every layout animation belongs to the shared document timeline", middle.sharedTimeline);
  await finishProbe();

  const large = await box("window-2");
  await armProbe(); await grip("window-2").dblclick();
  const shrinkingStart = await sample(0), shrinkingMiddle = await sample(.5), shrinkingEnd = await sample(.999);
  const s = shrinkingStart.windows.find(r => r.id === "window-2"), m = shrinkingMiddle.windows.find(r => r.id === "window-2"), e = shrinkingEnd.windows.find(r => r.id === "window-2");
  check("Shrinking begins at the actual large rectangle", near(s.width, large.width) && near(s.height, large.height));
  check("Shrinking dimensions animate instead of collapsing immediately", between(m.width, s.width, e.width) && between(m.height, s.height, e.height));
  await finishProbe();

  await armProbe();
  const movingGrip = await grip("window-1").boundingBox();
  await page.mouse.move(movingGrip.x + 140, movingGrip.y + 18); await page.mouse.down(); await page.mouse.move(movingGrip.x + 190, movingGrip.y + 90, { steps: 3 });
  const pickup = await sample(.5), liftedBefore = pickup.windows.find(r => r.id === "window-1");
  await page.mouse.move(movingGrip.x + 220, movingGrip.y + 110, { steps: 2 });
  const liftedAfter = (await sample(.5)).windows.find(r => r.id === "window-1");
  check("Pointer position advances without cancelling the pickup size morph", near(liftedAfter.x - liftedBefore.x, 30) && near(liftedAfter.y - liftedBefore.y, 20) && near(liftedAfter.width, liftedBefore.width));
  await finishProbe(); await page.keyboard.press("Escape"); await page.mouse.up(); await settle();

  if (!motionOnly) {
  const leftBefore = await box("window-1");
  await grip("window-2").getByRole("button", { name: "Window actions", exact: true }).click();
  await page.getByRole("menuitem", { name: "Open below", exact: true }).click();
  await page.getByRole("dialog", { name: "Add window", exact: true }).getByRole("button", { name: "Mert Kaya", exact: true }).click(); await settle();
  const current = await snapshot(), mert = Object.values(current.windows).find(w => w.source.kind === "dm" && w.source.peerId === previewIds.account("mert")).id;
  const rows = await Promise.all([box("window-2"), box(mert), box("window-3")]);
  check("Dropping/inserting below distributes three rows within the same column", rows.every(r => near(r.x, rows[0].x) && near(r.height, rows[0].height)) && rows[0].y < rows[1].y && rows[1].y < rows[2].y);
  check("A column insertion does not change the other column", near((await box("window-1")).x, leftBefore.x) && near((await box("window-1")).width, leftBefore.width));

  const stage = await page.locator(".workspace-stage").boundingBox(), leftGrip = await grip("window-1").boundingBox();
  await page.mouse.move(leftGrip.x + 140, leftGrip.y + 18); await page.mouse.down(); await page.mouse.move(stage.x + stage.width - 4, stage.y + stage.height / 2, { steps: 15 }); await settle(); await page.mouse.up(); await settle();
  const rightDock = await box("window-1");
  check("Right outer edge creates a full-height column", near(rightDock.height, stage.height) && near(rightDock.x + rightDock.width, stage.x + stage.width));
  check("Outer docking preserves every existing pane", await page.locator("[data-workspace-window]").count() === 4);
  await grip("window-1").getByRole("button", { name: "Window actions", exact: true }).click();
  await page.getByRole("menuitem", { name: "Place at edge", exact: true }).hover();
  await page.getByRole("menuitem", { name: "Left column", exact: true }).click(); await settle();
  const restoredLeft = await box("window-1");
  check("Full-height left placement remains recoverable from the menu", near(restoredLeft.x, stage.x) && near(restoredLeft.height, stage.height));
  const corner = await page.locator('.workspace-corner.is-se[aria-label*="general"]').boundingBox();
  await page.mouse.move(corner.x + 7, corner.y + 7); await page.mouse.down(); await page.mouse.move(corner.x - 53, corner.y + 7, { steps: 8 }); await page.mouse.up(); await settle();
  check("A docked full-height pane can still shrink", near((await box("window-1")).width, restoredLeft.width - 60));
  }
  } else {
    await grip("window-2").getByRole("button", { name: "Window actions", exact: true }).click();
    await page.getByRole("menuitem", { name: "Open below", exact: true }).click();
    await page.getByRole("dialog", { name: "Add window", exact: true }).getByRole("button", { name: "Mert Kaya", exact: true }).click(); await settle();
  }

  if (!motionOnly) {
  await page.locator('.workspace-nav-heading').getByRole("button", { name: "Layout", exact: true }).click();
  await page.getByRole("menuitem", { name: "Layout", exact: true }).hover(); await page.getByRole("menuitem", { name: "Balanced", exact: true }).click(); await settle();
  const sorted = await page.locator('[data-workspace-window]').evaluateAll(nodes => nodes.map(n => { const r = n.getBoundingClientRect(); return { id: n.dataset.workspaceWindow, x: r.x, y: r.y, width: r.width, height: r.height }; }).sort((a,b) => a.y-b.y || a.x-b.x));
  const top = sorted[0], bottom = sorted.filter(r => r.y > top.y + 10);
  const paneTitle = await grip(top.id).getAttribute("aria-label");
  const topCorner = await page.locator('.workspace-corner.is-se').evaluateAll((nodes, title) => { const n = nodes.find(node => node.getAttribute('aria-label')?.endsWith(`: ${title}`)); const r = n?.getBoundingClientRect(); return r && {x:r.x,y:r.y}; }, paneTitle);
  await page.mouse.move(topCorner.x + 7, topCorner.y + 7); await page.mouse.down(); await page.mouse.move(topCorner.x + 67, topCorner.y + 7, { steps: 8 }); await page.mouse.up(); await settle();
  check("Individual row width changes do not resize the row below", (await Promise.all(bottom.map(r => box(r.id)))).every((r,i) => near(r.x,bottom[i].x) && near(r.width,bottom[i].width) && near(r.height,bottom[i].height)));
  check("The horizontal neighbor fills the changed width", near((await box(top.id)).width, top.width + 60));
  check("Resizing keeps focus on the resized chat", (await snapshot()).focusedId === top.id);
  await shot("independent-row-width");
  await page.emulateMedia({ reducedMotion: "reduce" }); await grip(top.id).dblclick();
  check("Reduced motion commits instantly", await page.locator('.workspace-window,.workspace-material').evaluateAll(nodes => nodes.every(n => n.getAnimations().length === 0)));
  }
  check("No JavaScript errors", errors.length === 0);
  console.log(JSON.stringify({ passed: checks.length, errors }));
} catch(error) { errors.push(String(error)); await page.screenshot({path:path.join(output,"failure.png")}); console.error(error); process.exitCode=1; }
finally { await writeFile(path.join(output,rowWidthOnly ? "row-width-checks.json" : "checks.json"),JSON.stringify({checks,errors},null,2)); await browser.close(); }
