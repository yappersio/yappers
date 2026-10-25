// Explicit floating-mode regressions. The owner runs against an existing preview server.
// Select only remaining checks with --case=pane-bottom,stack-nav,tile-header (no reruns implied).
import { chromium } from "playwright-core";
import { mkdir, writeFile } from "node:fs/promises";
import path from "node:path";
import { previewIds } from "./preview/index.mjs";
import { waitForMotionLockFree } from "./preview/motion.mjs";

const allCases = ["pane-top", "pane-bottom", "pane-center", "edge-left", "edge-right", "edge-top", "edge-bottom", "edge-gutter", "edge-outside-bottom", "stack-header", "stack-nav", "tile-header", "tile-shortcut", "tile-menu"];
const filter = process.argv.find(argument => argument.startsWith("--case="))?.slice(7);
const cases = filter ? filter.split(",") : allCases;
if (cases.some(name => !allCases.includes(name))) throw new Error(`Unknown floating case: ${filter}`);
const port = Number(process.env.WORKSPACE_PREVIEW_PORT || 1460);
const locale = process.argv.includes("--tr") ? "tr" : "en";
const look = process.argv.find(argument => argument.startsWith("--look="))?.slice(7) ?? "night-dark";
const copy = locale === "tr" ? { float: "Serbest pencere", tile: "Yerine oturt", menu: "Pencere işlemleri" } : { float: "Float window", tile: "Tile window", menu: "Window actions" };
const viewport = { width: 1440, height: 900 }, ids = ["window-1", "window-2", "window-3"];
const output = path.resolve("../../target/workspace-floating", look, locale, filter ? cases.join("-") : "all");
await mkdir(output, { recursive: true });
await waitForMotionLockFree();
const browser = await chromium.launch({ executablePath: "C:/Program Files (x86)/Microsoft/Edge/Application/msedge.exe", headless: true });
const context = await browser.newContext({ viewport });
const page = await context.newPage(), checks = [], errors = [], evidence = [];
page.setDefaultTimeout(10_000);
page.on("pageerror", error => errors.push(error.message));
const check = (name, pass) => { checks.push({ name, pass: Boolean(pass) }); if (!pass) throw new Error(name); };
const settle = () => page.waitForTimeout(350);
const near = (a, b) => Math.abs(a - b) < 1;
const sameRect = (a, b) => Boolean(a && b) && ["x", "y", "width", "height"].every(key => near(a[key], b[key]));
const frame = id => page.locator(`[data-workspace-window="${id}"]`);
const grip = id => page.locator(`[data-workspace-grip="${id}"]`);
const toggle = id => grip(id).locator('[data-workspace-tool="floating"]');
const shot = name => page.screenshot({ path: path.join(output, `${name}.png`) });
const snapshot = () => page.evaluate(key => {
  const document = JSON.parse(localStorage.getItem(key));
  return document.workspaces[document.activeWorkspaceId];
}, `hub.workspaces.v1.${encodeURIComponent(previewIds.localAccountId)}`);
const rectangles = async () => Object.fromEntries(await Promise.all(ids.map(async id => [id, await frame(id).boundingBox()])));

async function reset() {
  await page.goto(`http://127.0.0.1:${port}/?${new URLSearchParams({ scenario: "workspaces-three", look, locale, quality: "full" })}`);
  await page.locator('[data-destination="workspaces"] a').click();
  await grip("window-3").waitFor();
  await settle();
}

async function checkMode(id, floating, label) {
  const state = await snapshot();
  check(label, Boolean(state.floating[id]) === floating
    && await frame(id).evaluate((node, expected) => node.classList.contains("is-floating") === expected, floating)
    && await toggle(id).getAttribute("aria-pressed") === String(floating)
    && await toggle(id).getAttribute("aria-label") === (floating ? copy.tile : copy.float));
}

async function focusFromNav(id) {
  const title = await grip(id).locator(".workspace-window-title").innerText();
  const subtitle = await grip(id).locator(".workspace-window-subtitle").allTextContents();
  let rows = page.locator(".workspace-nav .workspace-source-row").filter({ has: page.getByText(title, { exact: true }) });
  if (subtitle[0]) rows = rows.filter({ has: page.getByText(subtitle[0], { exact: true }) });
  if (await rows.count() !== 1) throw new Error(`Expected one existing navigation source for ${id}: ${title}`);
  await rows.click();
  await settle();
}

async function exposedGripPoint(id) {
  return grip(id).evaluate(header => {
    const rect = header.getBoundingClientRect();
    for (let offset = 20; offset < rect.width - 15; offset += 15) {
      const point = { x: rect.left + offset, y: rect.top + rect.height / 2 };
      const hit = document.elementFromPoint(point.x, point.y);
      if (hit?.closest("[data-workspace-grip]") === header && !hit.closest("button,input,textarea,[contenteditable=true]")) return point;
    }
    throw new Error(`No exposed noninteractive grip for ${header.dataset.workspaceGrip}`);
  });
}

async function beginDrag(id, destination) {
  const start = await exposedGripPoint(id);
  await page.mouse.move(start.x, start.y);
  await page.mouse.down();
  await page.mouse.move(destination.x, destination.y, { steps: 16 });
  await settle();
}

async function dragToPose(id, pose) {
  const rect = await frame(id).boundingBox(), start = await exposedGripPoint(id);
  await beginDrag(id, { x: pose.x + start.x - rect.x, y: pose.y + start.y - rect.y });
  await page.mouse.up();
  await settle();
}

async function beginProbe(movingId) {
  await page.evaluate(id => {
    const probe = { running: true, frames: [], movingId: id };
    window.__workspaceFloatingProbe = probe;
    const tick = () => {
      if (!probe.running) return;
      const rectangles = Object.fromEntries([...document.querySelectorAll("[data-workspace-window]")].filter(node => node.dataset.workspaceWindow !== id).map(node => {
        const rect = node.getBoundingClientRect();
        return [node.dataset.workspaceWindow, { x: rect.x, y: rect.y, width: rect.width, height: rect.height }];
      }));
      if (probe.frames.length < 600) probe.frames.push({ time: performance.now(), guides: document.querySelectorAll(".workspace-drop-guide").length, rectangles });
      requestAnimationFrame(tick);
    };
    requestAnimationFrame(tick);
  }, movingId);
}

async function endProbe() {
  return page.evaluate(() => {
    const probe = window.__workspaceFloatingProbe;
    probe.running = false;
    return probe.frames;
  });
}

async function dragCase(name) {
  await toggle("window-2").click(); await settle();
  await checkMode("window-2", true, `${name}: header explicitly enables floating mode`);
  const before = await snapshot(), rects = await rectangles(), stage = await page.locator(".workspace-stage").boundingBox();
  const general = rects["window-1"];
  const points = {
    "pane-top": { x: general.x + general.width * .4, y: general.y + 20 },
    "pane-bottom": { x: general.x + general.width * .4, y: general.y + general.height - 20 },
    "pane-center": { x: general.x + general.width / 2, y: general.y + general.height / 2 },
    "edge-left": { x: stage.x + 3, y: stage.y + stage.height * .43 },
    "edge-right": { x: stage.x + stage.width - 3, y: stage.y + stage.height * .43 },
    "edge-top": { x: stage.x + stage.width * .43, y: stage.y + 3 },
    "edge-bottom": { x: stage.x + stage.width * .43, y: stage.y + stage.height - 3 },
    "edge-gutter": { x: stage.x - 4, y: stage.y + stage.height * .43 },
    "edge-outside-bottom": { x: stage.x + stage.width * .43, y: stage.y + stage.height + 4 },
  };
  await beginProbe("window-2");
  await beginDrag("window-2", points[name]);
  await shot(`${name}-drag`);
  await page.mouse.up(); await settle();
  const samples = await endProbe(), after = await snapshot(), placed = await rectangles();
  check(`${name}: no docking guide appears during the entire gesture`, samples.length > 2 && samples.every(sample => sample.guides === 0));
  check(`${name}: neighbor panes never reflow during floating movement`, samples.every(sample => ["window-1", "window-3"].every(id => sameRect(sample.rectangles[id], rects[id]))));
  check(`${name}: root and source membership stay unchanged`, JSON.stringify(after.root) === JSON.stringify(before.root) && JSON.stringify(Object.keys(after.windows)) === JSON.stringify(Object.keys(before.windows)));
  await checkMode("window-2", true, `${name}: release retains floating mode`);
  check(`${name}: only Aiko's independent position changes`, !sameRect(placed["window-2"], rects["window-2"]) && ["window-1", "window-3"].every(id => sameRect(placed[id], rects[id])));
  evidence.push({ case: name, before, after, samples });
  await shot(`${name}-released`);
}

async function overlappingFloats() {
  const stage = await page.locator(".workspace-stage").boundingBox();
  const poses = [["window-2", 260, 100], ["window-1", 180, 160], ["window-3", 100, 220]];
  for (const [id, x, y] of poses) {
    await toggle(id).click(); await settle();
    await dragToPose(id, { x: stage.x + x, y: stage.y + y });
  }
  const state = await snapshot(), rects = await rectangles();
  if (state.root !== null || ids.some(id => !state.floating[id])) throw new Error("Overlapping fixture must contain exactly three floating panes");
  const intersection = Math.min(...ids.map(id => rects[id].x + rects[id].width)) - Math.max(...ids.map(id => rects[id].x));
  const intersectionY = Math.min(...ids.map(id => rects[id].y + rects[id].height)) - Math.max(...ids.map(id => rects[id].y));
  if (intersection <= 30 || intersectionY <= 30) throw new Error("Floating fixture does not overlap in both axes");
  return { state, rects };
}

async function verifyLayers(id, label) {
  const state = await snapshot();
  const layers = await page.locator("[data-workspace-window].is-floating").evaluateAll(nodes => nodes.map(content => {
    const material = content.previousElementSibling;
    const paint = new OffscreenCanvas(1,1).getContext("2d");
    paint.fillStyle = getComputedStyle(material).backgroundColor; paint.fillRect(0,0,1,1);
    return { id: content.dataset.workspaceWindow, focused: content.classList.contains("is-focused"), material: Number(getComputedStyle(material).zIndex), content: Number(getComputedStyle(content).zIndex), validMaterial: material.classList.contains("workspace-material"), opaque: paint.getImageData(0,0,1,1).data[3] === 255 };
  }));
  const sorted = layers.toSorted((a, b) => a.material - b.material);
  check(`${label}: focused pane owns the highest complete frame`, layers.length === 3 && state.focusedId === id && sorted.at(-1)?.id === id && sorted.at(-1)?.focused && layers.filter(item => item.focused).length === 1);
  check(`${label}: every material/content pair stays above the preceding whole frame`, sorted.every((item, index) => item.validMaterial && Number.isFinite(item.material) && item.content > item.material && (index === 0 || item.material > sorted[index - 1].content)));
  if (look.startsWith("pixel-") || look === "relay-dark") check(`${label}: opaque window surfaces hide lower-pane text`, layers.every(item => item.opaque));
  return layers;
}

async function stackCase(name) {
  const before = await overlappingFloats(), layers = [];
  for (const id of ["window-2", "window-1", "window-3"]) {
    if (name === "stack-nav") await focusFromNav(id);
    else { const point = await exposedGripPoint(id); await page.mouse.click(point.x, point.y); await settle(); }
    layers.push(await verifyLayers(id, `${name} ${id}`));
    const after = await snapshot(), rects = await rectangles();
    check(`${name} ${id}: focus preserves all three sources and floating positions`, Object.keys(after.windows).length === 3 && ids.every(key => after.floating[key] && sameRect(rects[key], before.rects[key])));
    await shot(`${name}-${id}`);
  }
  evidence.push({ case: name, layers });
}

async function tileCase(name) {
  const before = await overlappingFloats();
  await focusFromNav("window-1");
  if (name === "tile-header") await toggle("window-1").click();
  else if (name === "tile-shortcut") { await grip("window-1").focus(); await page.keyboard.press("Alt+Shift+f"); }
  else {
    await grip("window-1").getByRole("button", { name: copy.menu, exact: true }).click();
    await page.getByRole("menuitem", { name: copy.tile, exact: true }).click();
  }
  await settle();
  await checkMode("window-1", false, `${name}: explicit action tiles only the chosen pane`);
  const after = await snapshot(), rects = await rectangles();
  check(`${name}: General becomes the sole tile and the other floating frames stay fixed`, after.root === "window-1" && Object.keys(after.windows).length === 3 && ["window-2", "window-3"].every(id => after.floating[id] && sameRect(rects[id], before.rects[id])));
  await shot(`${name}-tiled`);
  if (name === "tile-shortcut") {
    await grip("window-1").focus(); await page.keyboard.press("Alt+Shift+f"); await settle();
    await checkMode("window-1", true, "tile-shortcut: the same shortcut restores floating mode");
    const restored = await snapshot(), shown = await rectangles();
    check("tile-shortcut: toggling back preserves both other floating panes", restored.root === null && ["window-2", "window-3"].every(id => restored.floating[id] && sameRect(shown[id], before.rects[id])));
    await shot(`${name}-floating-again`);
  }
  evidence.push({ case: name, before: before.state, after: await snapshot() });
}

try {
  for (const name of cases) {
    await reset();
    if (name.startsWith("pane-") || name.startsWith("edge-")) await dragCase(name);
    else if (name.startsWith("stack-")) await stackCase(name);
    else await tileCase(name);
  }
  check("No JavaScript errors in the selected floating cases", errors.length === 0);
  console.log(JSON.stringify({ cases, passed: checks.length, errors }));
} catch (error) {
  errors.push(String(error)); process.exitCode = 1;
  await page.screenshot({ path: path.join(output, "failure.png") });
  console.error(error);
} finally {
  await page.evaluate(() => { if (window.__workspaceFloatingProbe) window.__workspaceFloatingProbe.running = false; }).catch(() => {});
  await writeFile(path.join(output, "checks.json"), JSON.stringify({ cases, viewport, locale, look, checks, errors, evidence }, null, 2));
  await browser.close();
}
