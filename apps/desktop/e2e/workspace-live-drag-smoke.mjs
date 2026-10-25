// Real-time drag diagnostics: never pause, seek, or replace an animation's clock.
// Run from apps/desktop. Browser frame intervals are diagnostic, not a device FPS certification.
import { chromium } from "playwright-core";
import { mkdir, writeFile } from "node:fs/promises";
import path from "node:path";
import { waitForMotionLockFree } from "./preview/motion.mjs";

const argument = (name, fallback) => process.argv.find(value => value.startsWith(`--${name}=`))?.slice(name.length + 3) ?? fallback;
const look = argument("look", "night-dark"), cpu = Number(argument("cpu", "1"));
const label = argument("label", "baseline"), baseUrl = argument("base-url", "http://127.0.0.1:1460");
if (![1, 2, 4, 6].includes(cpu)) throw new Error("--cpu must be 1, 2, 4, or 6");
const output = path.resolve("../../target/workspace-live-drag", `${label}-${look}-cpu${cpu}`);
await mkdir(output, { recursive: true }); await waitForMotionLockFree();
const browser = await chromium.launch({ executablePath: "C:/Program Files (x86)/Microsoft/Edge/Application/msedge.exe", headless: true });
const context = await browser.newContext({ viewport: { width: 1440, height: 900 }, recordVideo: { dir: output, size: { width: 1440, height: 900 } } });
const page = await context.newPage(), session = await context.newCDPSession(page);
const errors = [], checks = [];
let evidence = null;
page.on("pageerror", error => errors.push(error.message));
const check = (name, pass, detail) => checks.push({ name, pass: Boolean(pass), ...(detail === undefined ? {} : { detail }) });
const nextFrame = () => page.evaluate(() => new Promise(resolve => requestAnimationFrame(resolve)));
const box = id => page.locator(`[data-workspace-window="${id}"]`).boundingBox();
const maxDelta = (a, b) => Math.max(...["x", "y", "width", "height"].map(key => Math.abs(a[key] - b[key])));

async function arm() {
  await page.evaluate(() => {
    const native = Element.prototype.animate;
    const nodes = new Map([...document.querySelectorAll("[data-workspace-window]")].map(node => [node.dataset.workspaceWindow, { content: node, body: node.querySelector("[data-workspace-body]"), material: node.previousElementSibling }]));
    const probe = window.__workspaceLiveProbe = { native, nodes, records: [], frames: [], events: [], running: true, raf: 0 };
    Element.prototype.animate = function (...args) {
      const createdAt = performance.now(), createdTimeline = document.timeline.currentTime;
      const animation = native.apply(this, args);
      if (this.matches?.(".workspace-window,.workspace-material")) {
        const content = this.matches(".workspace-window") ? this : this.nextElementSibling;
        const record = { element: this, animation, id: content?.dataset.workspaceWindow, layer: this.matches(".workspace-window") ? "content" : "material",
          createdAt, createdTimeline, nativeReturnAt: performance.now(), duration: Number(animation.effect.getTiming().duration),
          frames: animation.effect.getKeyframes().map(frame => ({ transform: frame.transform, clipPath: frame.clipPath, offset: frame.offset })), assigned: null, firstObserved: null, firstActive: null };
        probe.records.push(record);
        queueMicrotask(() => { record.assigned = { at: performance.now(), startTime: animation.startTime, currentTime: animation.currentTime, pending: animation.pending, state: animation.playState }; });
      }
      return animation;
    };
    const rect = node => { const { x, y, width, height } = node.getBoundingClientRect(); return { x, y, width, height }; };
    const glass = node => {
      const bounds = rect(node), style = getComputedStyle(node), clip = style.clipPath;
      let inset = [0, 0, 0, 0];
      if (clip.startsWith("inset(")) {
        const values = clip.slice(6, -1).split(/\s+round\s+/)[0].trim().split(/\s+/);
        const expanded = values.length === 1 ? [values[0], values[0], values[0], values[0]] : values.length === 2 ? [values[0], values[1], values[0], values[1]] : values.length === 3 ? [values[0], values[1], values[2], values[1]] : values;
        inset = expanded.map((value, index) => parseFloat(value) * (value.endsWith("%") ? (index % 2 ? bounds.width : bounds.height) / 100 : 1));
      }
      return { x: bounds.x + inset[3], y: bounds.y + inset[0], width: bounds.width - inset[1] - inset[3], height: bounds.height - inset[0] - inset[2], clip };
    };
    function sample(timestamp) {
      if (!probe.running) return;
      const now = performance.now();
      for (const record of probe.records) {
        if (record.firstActive) continue;
        const animation = record.animation;
        const state = { at: now, raf: timestamp, startTime: animation.startTime, currentTime: animation.currentTime, pending: animation.pending, state: animation.playState };
        if (!record.firstObserved) record.firstObserved = state;
        if (!animation.pending && animation.currentTime !== null && animation.playState !== "idle") record.firstActive = state;
      }
      probe.frames.push({ at: now, raf: timestamp, windows: [...document.querySelectorAll("[data-workspace-window]")].map(content => {
        const original = nodes.get(content.dataset.workspaceWindow), body = content.querySelector("[data-workspace-body]"), material = content.previousElementSibling;
        return { id: content.dataset.workspaceWindow, content: rect(content), material: glass(material),
          sameNodes: original?.content === content && original?.body === body && original?.material === material,
          textLength: body?.textContent?.trim().length ?? 0,
          motion: content.getAnimations().map(animation => ({ currentTime: animation.currentTime, startTime: animation.startTime, pending: animation.pending, state: animation.playState })) };
      }) });
      probe.raf = requestAnimationFrame(sample);
    }
    probe.raf = requestAnimationFrame(sample);
  });
}

async function mark(name, point) {
  await page.evaluate(({ name, point }) => window.__workspaceLiveProbe.events.push({ name, point, at: performance.now(), timeline: document.timeline.currentTime }), { name, point });
}

async function travel(from, to, steps, name) {
  await mark(`${name}:start`, from);
  for (let index = 1; index <= steps; index++) {
    const progress = index / steps;
    await page.mouse.move(from.x + (to.x - from.x) * progress, from.y + (to.y - from.y) * progress);
    await nextFrame();
  }
  await mark(`${name}:end`, to);
}

async function collect() {
  return page.evaluate(() => {
    const probe = window.__workspaceLiveProbe;
    probe.running = false; cancelAnimationFrame(probe.raf); Element.prototype.animate = probe.native;
    return { events: probe.events, frames: probe.frames, animations: probe.records.map(({ element, animation, ...record }) => ({ ...record,
      final: { startTime: animation.startTime, currentTime: animation.currentTime, state: animation.playState, pending: animation.pending }, connected: element.isConnected })) };
  });
}

try {
  await page.goto(`${baseUrl}/?scenario=workspaces-three&look=${encodeURIComponent(look)}&locale=en&quality=full`);
  await page.locator('[data-destination="workspaces"] a').click();
  await page.locator('[data-workspace-grip="window-3"]').waitFor(); await page.waitForTimeout(400);
  const general = await box("window-1"), aiko = await page.locator('[data-workspace-grip="window-2"]').boundingBox();
  const from = { x: aiko.x + 75, y: aiko.y + aiko.height / 2 }, pickup = { x: from.x + 5, y: from.y + 48 };
  const center = { x: general.x + general.width * .5, y: general.y + general.height * .5 };
  const lower = { x: center.x, y: general.y + general.height * .84 };
  await session.send("Emulation.setCPUThrottlingRate", { rate: cpu });
  await arm(); await mark("pointerdown", from);
  await page.mouse.move(from.x, from.y); await page.mouse.down();
  await travel(from, pickup, 4, "pickup");
  await travel(pickup, center, 20, "cross-center");
  await travel(center, lower, 7, "enter-lower-body");
  await mark("release", lower); await page.mouse.up();
  await page.waitForTimeout(550);
  evidence = await collect();
  await page.screenshot({ path: path.join(output, "settled.png") });

  const meaningful = evidence.animations.filter(record => record.frames.length > 1 && JSON.stringify(record.frames[0]) !== JSON.stringify({ ...record.frames.at(-1), offset: record.frames[0].offset }));
  const started = meaningful.filter(record => record.firstActive && record.duration > 0);
  const starts = started.map(record => ({ id: record.id, layer: record.layer, duration: record.duration,
    creationFrameAge: record.createdAt - Number(record.createdTimeline), assignedFrameAge: record.assigned?.at - Number(record.assigned?.startTime),
    firstObservedProgress: Number(record.firstActive.currentTime) / record.duration,
    firstObservedLatency: record.firstActive.at - record.createdAt,
    firstObservedState: record.firstActive.state }));
  const neighborFlights = started.filter(record => record.layer === "content" && record.id !== "window-2").flatMap(record => {
    const transform = frame => [...String(frame.transform).matchAll(/-?\d+(?:\.\d+)?/g)].map(match => Number(match[0]));
    const from = transform(record.frames[0]), to = transform(record.frames.at(-1));
    if (Math.max(Math.abs(from[0] - to[0]), Math.abs(from[1] - to[1])) < 8
      && Math.max(Math.abs((from[2] ?? 1) - (to[2] ?? 1)), Math.abs((from[3] ?? 1) - (to[3] ?? 1))) < .04) return [];
    const samples = evidence.frames.flatMap(frame => {
      const window = frame.windows.find(window => window.id === record.id);
      const motion = window?.motion.find(motion => motion.startTime === record.firstActive.startTime);
      return motion && motion.currentTime > 0 && motion.currentTime < record.duration * .99 ? [{ raf: frame.raf, rect: window.content }] : [];
    });
    const distinct = new Set(samples.map(sample => [sample.rect.x, sample.rect.y, sample.rect.width, sample.rect.height].map(value => Math.round(value)).join(":")));
    return [{ id: record.id, startTime: record.firstActive.startTime, intermediateFrames: samples.length, distinctIntermediatePoses: distinct.size }];
  });
  const intervals = evidence.frames.slice(1).map((frame, index) => frame.raf - evidence.frames[index].raf).sort((a, b) => a - b);
  const summary = { label, cpu, look, observedFrames: evidence.frames.length, meaningfulAnimations: meaningful.length,
    frameIntervalsMs: { median: intervals[Math.floor(intervals.length / 2)], p95: intervals[Math.floor(intervals.length * .95)], max: intervals.at(-1), over50ms: intervals.filter(value => value > 50).length },
    starts, neighborFlights, note: "Observed requestAnimationFrame intervals and geometry in this instrumented browser run; not physical presentation timestamps or device FPS certification." };
  check("Real chat bodies retain their DOM identity and text through the drag", evidence.frames.every(frame => frame.windows.length === 3 && frame.windows.every(window => window.sameNodes && window.textLength > 0)));
  const mismatches = evidence.frames.flatMap(frame => frame.windows.map(window => ({ at: frame.at, id: window.id, delta: maxDelta(window.content, window.material) }))).filter(value => value.delta > 2);
  check("Every sampled unpaused frame keeps painted glass and content aligned", mismatches.length === 0, mismatches.slice(0, 8));
  check("Neighbor layout changes produce real intermediate frame geometry", ["window-1", "window-3"].some(id => {
    const positions = new Set(evidence.frames.map(frame => frame.windows.find(window => window.id === id)?.content).filter(Boolean).map(rect => [rect.x, rect.y, rect.width, rect.height].map(value => Math.round(value)).join(":")));
    return positions.size >= 5;
  }));
  const late = starts.filter(record => record.id !== "window-2" && record.firstObservedProgress > .4);
  check("Neighbor morphs do not lose most of their entry before their first observed active frame", late.length === 0 && starts.some(record => record.id !== "window-2"), late);
  const undersampled = neighborFlights.filter(flight => flight.distinctIntermediatePoses < 3);
  check("Each substantial neighbor morph presents multiple intermediate poses before completion", neighborFlights.length > 0 && undersampled.length === 0, undersampled);
  const afterGeneral = await box("window-1"), afterAiko = await box("window-2");
  check("Aiko lands below General after crossing its center", Math.abs(afterGeneral.x - afterAiko.x) < 1.5 && afterAiko.y >= afterGeneral.y + afterGeneral.height);
  check("No JavaScript errors", errors.length === 0);
  await writeFile(path.join(output, "summary.json"), JSON.stringify(summary, null, 2));
  console.log(JSON.stringify({ passed: checks.filter(check => check.pass).length, failed: checks.filter(check => !check.pass).map(check => check.name), frameIntervalsMs: summary.frameIntervalsMs, lateStarts: late.length, undersampled: undersampled.length, output }));
  if (checks.some(check => !check.pass)) process.exitCode = 1;
} catch (error) {
  errors.push(String(error)); console.error(error); process.exitCode = 1;
  try { evidence ??= await collect(); } catch { /* Probe may not have been installed. */ }
  await page.screenshot({ path: path.join(output, "failure.png") });
} finally {
  await writeFile(path.join(output, "checks.json"), JSON.stringify({ checks, errors }, null, 2));
  if (evidence) await writeFile(path.join(output, "frames.json"), JSON.stringify(evidence, null, 2));
  await context.close(); await browser.close();
}
