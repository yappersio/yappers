// Interrupted drag morphs on isolated preview data. Run from apps/desktop.
import { chromium } from "playwright-core";
import { mkdir, writeFile } from "node:fs/promises";
import path from "node:path";
import { previewIds } from "./preview/index.mjs";
import { waitForMotionLockFree } from "./preview/motion.mjs";

const argument = (name, fallback) => process.argv.find(value => value.startsWith(`--${name}=`))?.slice(name.length + 3) ?? fallback;
const mode = argument("mode", "all"), look = argument("look", "night-dark");
const baseUrl = argument("base-url", "http://127.0.0.1:1460");
if (!["all", "rapid", "middle", "reduced"].includes(mode)) throw new Error(`Unknown mode: ${mode}`);
const output = path.resolve("../../target/workspace-drag-morph", look, mode);
await mkdir(output, { recursive: true });
await waitForMotionLockFree();
const browser = await chromium.launch({ executablePath: "C:/Program Files (x86)/Microsoft/Edge/Application/msedge.exe", headless: true });
const page = await browser.newPage({ viewport: { width: 1440, height: 900 } });
const checks = [], errors = [], frames = [];
page.on("pageerror", error => errors.push(error.message));
const check = (name, pass, detail) => {
  checks.push({ name, pass: Boolean(pass), ...(detail === undefined ? {} : { detail }) });
  if (!pass) throw new Error(name);
};
const box = id => page.locator(`[data-workspace-window="${id}"]`).boundingBox();
const grip = id => page.locator(`[data-workspace-grip="${id}"]`);
const settle = () => page.waitForTimeout(350);
const render = () => page.evaluate(() => new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(resolve))));
const delta = (a, b) => Math.max(...["x", "y", "width", "height"].map(key => Math.abs(a[key] - b[key])));
const near = (a, b) => Math.abs(a - b) < 1.5;
const workspace = () => page.evaluate(key => { const document = JSON.parse(localStorage.getItem(key)); return document.workspaces[document.activeWorkspaceId]; }, `hub.workspaces.v1.${encodeURIComponent(previewIds.localAccountId)}`);

async function reset() {
  await page.emulateMedia({ reducedMotion: "no-preference" });
  await page.goto(`${baseUrl}/?scenario=workspaces-three&look=${encodeURIComponent(look)}&locale=en&quality=full`);
  await page.locator('[data-destination="workspaces"] a').click();
  await grip("window-3").waitFor(); await settle();
}

// The pointer events and React commits are real. Freeze only Workspace animations
// after installation, so retargets always interrupt a known pose.
async function armProbe() {
  await page.evaluate(() => {
    const native = Element.prototype.animate;
    const nodes = new Map([...document.querySelectorAll("[data-workspace-window]")].map(node => [node.dataset.workspaceWindow, { content: node, material: node.previousElementSibling, body: node.querySelector("[data-workspace-body]") }]));
    const probe = window.__workspaceDragProbe = { native, nodes, records: [] };
    Element.prototype.animate = function (...args) {
      const animation = native.apply(this, args);
      if (this.matches?.(".workspace-window,.workspace-material")) {
        const record = { element: this, animation, start: null };
        probe.records.push(record);
        queueMicrotask(() => {
          if (animation.playState !== "idle") {
            record.start = animation.startTime;
            animation.pause(); animation.currentTime = 0;
          }
        });
      }
      return animation;
    };
    const rect = node => {
      const { x, y, width, height } = node.getBoundingClientRect();
      return { x, y, width, height };
    };
    const paintedMaterial = node => {
      const bounds = rect(node), style = getComputedStyle(node), clip = style.clipPath;
      const matrix = new DOMMatrixReadOnly(style.transform === "none" ? undefined : style.transform);
      let inset = [0, 0, 0, 0];
      if (clip.startsWith("inset(")) {
        const values = clip.slice(6, -1).split(/\s+round\s+/)[0].trim().split(/\s+/);
        const expanded = values.length === 1 ? [values[0], values[0], values[0], values[0]]
          : values.length === 2 ? [values[0], values[1], values[0], values[1]]
          : values.length === 3 ? [values[0], values[1], values[2], values[1]] : values;
        inset = expanded.map((value, index) => parseFloat(value) * (value.endsWith("%") ? (index % 2 ? bounds.width : bounds.height) / 100 : 1));
      } else if (clip !== "none" && !clip.startsWith("polygon(")) throw new Error(`Unexpected material clip: ${clip}`);
      return { x: bounds.x + inset[3], y: bounds.y + inset[0], width: bounds.width - inset[1] - inset[3], height: bounds.height - inset[0] - inset[2], clip,
        unscaled: Math.abs(matrix.a - 1) < .001 && Math.abs(matrix.d - 1) < .001 && Math.abs(matrix.b) < .001 && Math.abs(matrix.c) < .001 };
    };
    probe.read = () => ({
      records: probe.records.length,
      active: probe.records.filter(record => record.animation.playState !== "idle" && record.animation.playState !== "finished").length,
      windows: [...document.querySelectorAll("[data-workspace-window]")].map(content => {
        const id = content.dataset.workspaceWindow, material = content.previousElementSibling, original = nodes.get(id);
        return { id, content: rect(content), material: paintedMaterial(material),
          sameNode: original?.content === content && original?.material === material && original?.body === content.querySelector("[data-workspace-body]") };
      }),
    });
  });
}

async function sample(label, progress) {
  const result = await page.evaluate(progress => {
    const probe = window.__workspaceDragProbe;
    if (progress !== null) for (const { animation } of probe.records) {
      if (animation.playState !== "idle" && animation.playState !== "finished") animation.currentTime = Number(animation.effect.getTiming().duration) * progress;
    }
    return probe.read();
  }, progress ?? null);
  frames.push({ label, ...result });
  return result;
}

function assertSurface(label, sample, expectedCount) {
  check(`${label}: every pane and source body retains its DOM identity`, sample.windows.length === expectedCount && sample.windows.every(window => window.sameNode));
  const mismatch = sample.windows.map(window => ({ id: window.id, delta: delta(window.content, window.material) }));
  check(`${label}: painted glass and live content occupy the same rectangle`, mismatch.every(item => item.delta < 1.5), mismatch);
  check(`${label}: glass never scales`, sample.windows.every(window => window.material.unscaled));
}

function assertContinuous(label, before, after, movingId) {
  const changes = before.windows.filter(window => window.id !== movingId).map(window => {
    const next = after.windows.find(candidate => candidate.id === window.id);
    return { id: window.id, content: next ? delta(window.content, next.content) : Infinity, material: next ? delta(window.material, next.material) : Infinity };
  });
  check(`${label}: interrupted neighbors continue from their displayed pose`, changes.every(change => change.content < 1.5 && change.material < 1.5), changes);
}

async function startDrag(id) {
  const header = await grip(id).boundingBox();
  const x = header.x + Math.min(80, header.width / 3), y = header.y + header.height / 2;
  await page.mouse.move(x, y); await page.mouse.down();
  await page.mouse.move(x + 12, y + 45); await render();
  return sample("pickup", .12);
}

async function retarget(label, point, movingId, count) {
  const before = await sample(`${label}: before`);
  await page.mouse.move(point.x, point.y); await render();
  const start = await sample(`${label}: start`);
  assertSurface(`${label} start`, start, count);
  assertContinuous(label, before, start, movingId);
  check(`${label}: creates a new morph before the prior one finishes`, before.active > 0 && start.records > before.records);
  const middle = await sample(`${label}: interrupted midpoint`, .14);
  assertSurface(`${label} midpoint`, middle, count);
  check(`${label}: neighbors visibly travel through intermediate geometry`, middle.windows.some(window => window.id !== movingId && delta(window.content, start.windows.find(previous => previous.id === window.id).content) > .5));
}

async function finishCurrent() {
  await page.evaluate(() => {
    for (const { animation } of window.__workspaceDragProbe.records) if (animation.playState !== "idle" && animation.playState !== "finished") animation.finish();
  });
  await render();
}

async function completeDrag(label, movingId, count) {
  const before = await sample(`${label}: before release`);
  await page.mouse.up(); await render();
  const released = await sample(`${label}: release`);
  assertSurface(`${label} release`, released, count);
  assertContinuous(`${label} release`, before, released, movingId);
  await sample(`${label}: landing midpoint`, .2); await finishCurrent();
  const settled = await sample(`${label}: settled`);
  assertSurface(`${label} settled`, settled, count);
  // A cancelled animation must have no authority to write a prior destination,
  // including when an already queued finish event is delivered after replacement.
  const retired = await page.evaluate(() => {
    const records = window.__workspaceDragProbe.records.filter(record => record.animation.playState === "idle");
    records.forEach(({ animation }) => animation.dispatchEvent(new Event("finish")));
    return records.length;
  });
  await render();
  const afterOldFinish = await sample(`${label}: after retired finish events`);
  check(`${label}: retired finish events cannot restore an old destination`, retired > 0 && settled.windows.every(window => {
    const after = afterOldFinish.windows.find(candidate => candidate.id === window.id);
    return after && delta(window.content, after.content) < 1.5 && delta(window.material, after.material) < 1.5;
  }));
  await settle();
  const later = await sample(`${label}: stable after settlement`);
  check(`${label}: final geometry remains stable after callbacks drain`, settled.windows.every(window => delta(window.content, later.windows.find(candidate => candidate.id === window.id).content) < 1.5));
  await page.screenshot({ path: path.join(output, `${label}.png`) });
  await page.evaluate(() => { Element.prototype.animate = window.__workspaceDragProbe.native; delete window.__workspaceDragProbe; });
}

async function rapid() {
  await reset();
  const target = await box("window-2"), lower = await box("window-3"), stage = await page.locator(".workspace-stage").boundingBox();
  await armProbe(); await startDrag("window-1");
  await retarget("rapid center swap", { x: target.x + target.width / 2, y: target.y + target.height / 2 }, "window-1", 3);
  await retarget("rapid row insertion", { x: lower.x + lower.width / 2, y: lower.y + 20 }, "window-1", 3);
  await retarget("rapid outer column", { x: stage.x + stage.width - 4, y: stage.y + stage.height / 2 }, "window-1", 3);
  await completeDrag("rapid", "window-1", 3);
  const right = await box("window-1");
  check("Rapid retarget commits a full-height right column", near(right.y, stage.y) && near(right.height, stage.height) && near(right.x + right.width, stage.x + stage.width));
}

async function middle() {
  await reset();
  await grip("window-2").getByRole("button", { name: "Window actions", exact: true }).click();
  await page.getByRole("menuitem", { name: "Open below", exact: true }).click();
  await page.getByRole("dialog", { name: "Add window", exact: true }).getByRole("button", { name: "Mert Kaya", exact: true }).click();
  await settle();
  const state = await workspace(), id = Object.values(state.windows).find(window => window.source.kind === "dm" && window.source.peerId === previewIds.account("mert")).id;
  const top = await box("window-2"), center = await box(id), bottom = await box("window-3"), left = await box("window-1"), stage = await page.locator(".workspace-stage").boundingBox();
  check("Middle-row fixture contains three stacked rows", near(top.x, center.x) && near(center.x, bottom.x) && top.y < center.y && center.y < bottom.y);
  await armProbe(); await startDrag(id);
  await retarget("middle row center swap", { x: left.x + left.width / 2, y: left.y + left.height / 2 }, id, 4);
  await retarget("middle row edge insertion", { x: left.x + left.width / 2, y: left.y + 20 }, id, 4);
  await retarget("middle row new right column", { x: stage.x + stage.width - 4, y: stage.y + stage.height / 2 }, id, 4);
  await completeDrag("middle", id, 4);
  const moved = await box(id), remaining = await Promise.all([box("window-2"), box("window-3")]);
  check("Extracted middle row occupies a new full-height right column", near(moved.y, stage.y) && near(moved.height, stage.height) && near(moved.x + moved.width, stage.x + stage.width));
  const gap = center.y - top.y - top.height;
  check("Remaining rows preserve order and fill their column", near(remaining[0].x, remaining[1].x) && near(remaining[0].width, remaining[1].width)
    && near(remaining[0].y, stage.y) && near(remaining[1].y + remaining[1].height, stage.y + stage.height)
    && near(remaining[1].y - remaining[0].y - remaining[0].height, gap) && remaining.every(row => row.height >= 160));
}

async function reduced() {
  await reset(); await page.emulateMedia({ reducedMotion: "reduce" });
  const target = await box("window-2"), stage = await page.locator(".workspace-stage").boundingBox();
  await armProbe(); await startDrag("window-1");
  for (const [label, point] of [["center", { x: target.x + target.width / 2, y: target.y + target.height / 2 }], ["outer", { x: stage.x + stage.width - 4, y: stage.y + stage.height / 2 }]]) {
    await page.mouse.move(point.x, point.y); await render();
    const result = await sample(`reduced ${label}`);
    assertSurface(`reduced ${label}`, result, 3);
    check(`Reduced-motion ${label} commits without active animations`, result.active === 0);
  }
  await page.mouse.up(); await render();
  const result = await sample("reduced release");
  assertSurface("reduced release", result, 3);
  check("Reduced-motion release is immediate", result.active === 0);
  await page.evaluate(() => { Element.prototype.animate = window.__workspaceDragProbe.native; delete window.__workspaceDragProbe; });
}

try {
  if (mode === "all" || mode === "rapid") await rapid();
  if (mode === "all" || mode === "middle") await middle();
  if (mode === "all" || mode === "reduced") await reduced();
  check("No JavaScript errors", errors.length === 0);
  console.log(JSON.stringify({ passed: checks.length, mode, look, output }));
} catch (error) {
  errors.push(String(error)); console.error(error); process.exitCode = 1;
  await page.screenshot({ path: path.join(output, "failure.png") });
} finally {
  await writeFile(path.join(output, "checks.json"), JSON.stringify({ checks, errors }, null, 2));
  await writeFile(path.join(output, "frames.json"), JSON.stringify(frames, null, 2));
  await browser.close();
}
