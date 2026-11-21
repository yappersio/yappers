// Every animated or toggled transition in the desktop and phone UI (owner brief 2026-11-21):
// the panels, sheets, drawers, menus, dialogs, call strip, composer, toast deck, route changes,
// look switches, skeletons, timeline arrivals and history loads, all in the same frame-by-frame
// pattern as `header-tool-stability.mjs`.
//
//   node e2e/preview/ui-motion-stability.mjs [--port 1470] [--look all|sky-dark,...]
//     [--width desktop|phone|both] [--case name,...]
//
// For one transition the recorder samples, on every animation frame:
// - the set of visible controls in the watched chrome; a kept control must not vanish, and the
//   set may change only once (the transition's own start and end);
// - each kept control's box: it may move only between its start and end position, never back
//   or past it;
// - each kept control's visible area under every clipping ancestor: a moving frame may not cut
//   a control that is whole before and after the transition, except while the frame is smaller
//   than the control itself;
// - text containers' layout size: a text block reflows once at most, and never twice;
// - the page's layout-shift entries after the transition ends, and every watched box 400 ms
//   later: nothing may move once the transition has settled.
//
// Starts its own preview server and headless Edge, and closes both before it exits.
import { spawn } from "node:child_process";
import path from "node:path";
import { fileURLToPath } from "node:url";

import { chromium } from "playwright-core";

import { previewIds } from "./index.mjs";

const here = path.dirname(fileURLToPath(import.meta.url));
const desktopDir = path.resolve(here, "..", "..");
const vite = path.join(desktopDir, "node_modules", "vite", "bin", "vite.js");
const LOOK_IDS = ["sky-light", "sky-dark", "night-dark", "lens-light", "lens-dark", "horizon-dark",
  "pixel-light", "pixel-dark", "relay-dark", "terminal-dark"];
/** A sub-pixel layout noise a kept control may show against its path. */
const TOLERANCE_PX = 2;
/** Sub-pixel text layout noise. */
const TEXT_TOLERANCE_PX = 1.5;
/** A settled box may move this much in the 400 ms after the recording and still count as stable. */
const POST_TOLERANCE_PX = 1.5;
/** Android WebView UA: the app picks its phone shell from the user agent alone. */
const MOBILE_USER_AGENT =
  "Mozilla/5.0 (Linux; Android 14; Pixel 8) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/126.0.0.0 Mobile Safari/537.36";

function option(name, fallback) {
  const index = process.argv.indexOf(`--${name}`);
  return index >= 0 && process.argv[index + 1] ? process.argv[index + 1] : fallback;
}
const port = Number(option("port", "1470"));
const lookOption = option("look", "all");
const looks = lookOption === "all" ? LOOK_IDS : lookOption.split(",");
const widthOption = option("width", "both");
const caseOption = option("case", "all");
const origin = `http://127.0.0.1:${port}`;
const { space, channel, account } = previewIds;
const TOKYO = space("tokyo");
const GENERAL = channel("tokyo", "general");
const LOUNGE = channel("tokyo", "lounge");
const TRIP = channel("tokyo", "trip-planning");
const CHANNEL_ROUTE = `/spaces/${TOKYO}/channels/${GENERAL}`;
const LOUNGE_ROUTE = `/spaces/${TOKYO}/channels/${LOUNGE}`;
const TRIP_ROUTE = `/spaces/${TOKYO}/channels/${TRIP}`;
const DM_ROUTE = `/messages/classic/${account("elif")}`;

async function serverReady() {
  try { return (await fetch(origin)).ok; } catch { return false; }
}

async function startServer() {
  const server = spawn(process.execPath, [vite, "--configLoader", "runner", "--mode", "preview", "--host",
    "127.0.0.1", "--port", String(port), "--strictPort"], { cwd: desktopDir, stdio: "ignore", windowsHide: true });
  const deadline = Date.now() + 30_000;
  while (!(await serverReady())) {
    if (server.exitCode !== null || Date.now() > deadline) throw new Error("preview server did not start");
    await new Promise((resolve) => setTimeout(resolve, 100));
  }
  return server;
}

/** A click through the DOM (the element may be in a portal or a headless-only surface). */
async function click(page, selector) {
  await page.locator(selector).first().click();
}


/** A phone's left-edge swipe: the drawer has no header button, so the gesture is its door. */
async function swipeOpenDrawer(page) {
  const client = await page.context().newCDPSession(page);
  try {
    const y = 420;
    await client.send("Input.dispatchTouchEvent", { type: "touchStart", touchPoints: [{ x: 5, y, id: 1 }] });
    for (let step = 1; step <= 12; step += 1) {
      await client.send("Input.dispatchTouchEvent", { type: "touchMove", touchPoints: [{ x: 5 + step * 20, y, id: 1 }] });
    }
    await client.send("Input.dispatchTouchEvent", { type: "touchEnd", touchPoints: [] });
  } finally {
    await client.detach();
  }
  await page.waitForFunction(() => document.querySelector('.mobile-drawer[data-side="left"]')?.getAttribute("data-exposed") === "true",
    undefined, { timeout: 5_000 });
  await page.waitForTimeout(450);
}

/** Waits for the shell's docked motion to end and the page to settle. */
async function settle(page) {
  await page.waitForFunction(() => document.querySelector('[data-context-motion="busy"]') === null,
    undefined, { timeout: 5_000 }).catch(() => console.log("  (motion still busy after 5 s)"));
  await page.waitForTimeout(350);
}

/** The in-page recorder. One instance per case (installed before the action). */
function installRecorder(config) {
  const CONTROL_SELECTOR = 'button, input, textarea, a[href], [role="button"], [role="menuitem"], [role="tab"], [role="switch"], [role="slider"]';
  const TEXT_SELECTOR = 'p, h1, h2, h3, h4, h5, h6, label, [data-type], [data-truncate], button > span';
  const roots = config.watch.flatMap((selector) => [...document.querySelectorAll(selector)]).filter((root) => root !== null);
  const textRoots = config.text === undefined
    ? roots
    : config.text.flatMap((selector) => [...document.querySelectorAll(selector)]).filter((root) => root !== null);
  const elementKeys = new Map();
  const textKeys = new Map();

  function clipRect(node) {
    let rect = { left: -Infinity, top: -Infinity, right: Infinity, bottom: Infinity };
    let width = Infinity;
    let hardRect = { left: -Infinity, top: -Infinity, right: Infinity, bottom: Infinity };
    let hardWidth = Infinity;
    let source = "";
    const chain = [];
    for (let parent = node.parentElement; parent !== null && parent !== document.body; parent = parent.parentElement) {
      // The window itself clips a surface that is still sliding in; that is not a frame cutting
      // its own content. Only clips inside the moving surface count.
      if (parent.matches('[data-scope="shell"][data-part="root"], .mobile-shell, [data-hub-layer-root]')) break;
      const style = getComputedStyle(parent);
      const overflow = `${style.overflowX} ${style.overflowY}`;
      if (!/(hidden|clip|auto|scroll)/u.test(overflow)) continue;
      const box = parent.getBoundingClientRect();
      const scaleX = parent.offsetWidth > 0 ? box.width / parent.offsetWidth : 1;
      const scaleY = parent.offsetHeight > 0 ? box.height / parent.offsetHeight : 1;
      const left = box.left + parent.clientLeft * scaleX;
      const top = box.top + parent.clientTop * scaleY;
      const right = left + parent.clientWidth * scaleX;
      const bottom = top + parent.clientHeight * scaleY;
      if (right <= left || bottom <= top) continue;
      rect = {
        left: Math.max(rect.left, left), top: Math.max(rect.top, top),
        right: Math.min(rect.right, right), bottom: Math.min(rect.bottom, bottom),
      };
      width = Math.min(width, right - left);
      if (/(hidden|clip)/u.test(overflow)) {
        hardRect = {
          left: Math.max(hardRect.left, left), top: Math.max(hardRect.top, top),
          right: Math.min(hardRect.right, right), bottom: Math.min(hardRect.bottom, bottom),
        };
        hardWidth = Math.min(hardWidth, right - left);
        if (source === "") source = parent.getAttribute("data-part") ?? parent.className;
        chain.push({ part: parent.getAttribute("data-part"), cls: String(parent.className).slice(0, 60), left, right, top, bottom });
        continue;
      }
      // A scroller is the reader's own viewport: what sits below its fold is reachable by
      // scrolling, not cut by the surface around it.
      if (/(auto|scroll)/u.test(overflow)) break;
    }
    return { rect, width, hardRect, hardWidth, source, chain };
  }

  function ratioOf(box, clip, hard = false) {
    const rect = hard ? clip.hardRect : clip.rect;
    if (rect === undefined) return 1;
    const width = Math.max(0, Math.min(box.right, rect.right) - Math.max(box.left, rect.left));
    const height = Math.max(0, Math.min(box.bottom, rect.bottom) - Math.max(box.top, rect.top));
    const area = Math.max(1, box.width * box.height);
    return Math.min(1, (width * height) / area);
  }

  function semantic(node) {
    const scope = node.closest("[data-scope]")?.getAttribute("data-scope") ?? "";
    const part = node.closest("[data-part]")?.getAttribute("data-part") ?? "";
    const tool = node.closest("[data-tool]")?.getAttribute("data-tool") ?? "";
    const action = node.getAttribute("data-mobile-action") ?? "";
    const label = node.getAttribute("aria-label") ?? node.getAttribute("placeholder") ??
      node.getAttribute("title") ?? (node.textContent ?? "").trim().slice(0, 48);
    return [scope, part, tool, action, node.tagName, label].join("|");
  }

  function keyOf(node, keys, prefix) {
    if (keys.has(node)) return keys.get(node);
    const base = `${prefix}${semantic(node)}`;
    const same = [...keys.entries()].filter(([other, key]) => other !== node && key.startsWith(base)).length;
    const key = `${base}@${same}`;
    keys.set(node, key);
    return key;
  }

  function controlSample() {
    const seen = new Set();
    const controls = [];
    for (const [rootIndex, root] of roots.entries()) {
      if (!root.isConnected) continue;
      for (const node of root.querySelectorAll(CONTROL_SELECTOR)) {
        if (seen.has(node) || !(node instanceof HTMLElement)) continue;
        seen.add(node);
        if (!node.checkVisibility({ visibilityProperty: true, contentVisibilityAuto: true })) continue;
        const box = node.getBoundingClientRect();
        if (box.width < 0.5 || box.height < 0.5) continue;
        const clip = clipRect(node);
        controls.push({
          key: keyOf(node, elementKeys, `c:${rootIndex}:`),
          x: box.left, y: box.top, width: box.width, height: box.height,
          ratio: ratioOf(box, clip), clipWidth: clip.width,
          hardRatio: ratioOf(box, clip, true),
          hardClipWidth: clip.hardWidth, clipSource: clip.source,
          hardClip: clip.hardRect === undefined ? null : { left: clip.hardRect.left, right: clip.hardRect.right },
          screen: { left: box.left, right: box.right },
          chain: clip.chain,
        });
      }
    }
    controls.sort((a, b) => (a.key < b.key ? -1 : a.key > b.key ? 1 : 0));
    return controls;
  }

  function textSample() {
    const seen = new Set();
    const texts = [];
    for (const [rootIndex, root] of textRoots.entries()) {
      if (!root.isConnected) continue;
      for (const node of root.querySelectorAll(TEXT_SELECTOR)) {
        if (seen.has(node) || !(node instanceof HTMLElement)) continue;
        seen.add(node);
        if (node.closest(CONTROL_SELECTOR) !== null) continue;
        if (!node.checkVisibility({ visibilityProperty: true, contentVisibilityAuto: true })) continue;
        if ((node.textContent ?? "").trim().length === 0) continue;
        const box = node.getBoundingClientRect();
        if (box.width < 0.5 || box.height < 0.5) continue;
        let scaleX = 1, scaleY = 1;
        for (let parent = node; parent !== null && parent !== document.body; parent = parent.parentElement) {
          const transform = getComputedStyle(parent).transform;
          if (transform === "none" || !transform.startsWith("matrix")) continue;
          const [a, b, c, d] = transform.slice(transform.indexOf("(") + 1, -1).split(",").map(Number);
          scaleX *= Math.hypot(a, b) || 1;
          scaleY *= Math.hypot(c, d) || 1;
        }
        texts.push({
          key: keyOf(node, textKeys, `t:${rootIndex}:`),
          width: Math.round(box.width / (scaleX || 1) * 2) / 2,
          height: Math.round(box.height / (scaleY || 1) * 2) / 2,
        });
      }
    }
    texts.sort((a, b) => (a.key < b.key ? -1 : a.key > b.key ? 1 : 0));
    return texts;
  }

  function anchorSample() {
    if (config.anchor === undefined) return null;
    const node = document.querySelector(config.anchor);
    if (node === null) return null;
    const viewport = config.scroll;
    const y = node.getBoundingClientRect().top;
    return { y, scrollTop: viewport === undefined ? null : document.querySelector(viewport)?.scrollTop ?? null };
  }

  const state = { frames: [], shifts: [], running: true, stoppedAt: 0, observer: null };
  window.__UI_MOTION_STABILITY__ = state;
  try {
    state.observer = new PerformanceObserver((list) => {
      for (const entry of list.getEntries()) state.shifts.push({ at: entry.startTime, value: entry.value, input: entry.hadRecentInput });
    });
    state.observer.observe({ type: "layout-shift", buffered: false });
  } catch {
    state.observer = null;
  }
  const sample = () => {
    state.frames.push({
      at: performance.now(),
      controls: controlSample(),
      texts: config.text === undefined ? [] : textSample(),
      anchor: anchorSample(),
    });
    if (state.running) requestAnimationFrame(sample);
  };
  sample();
  window.__UI_MOTION_STABILITY__.stop = () => {
    state.running = false;
    state.stoppedAt = performance.now();
    state.observer?.disconnect();
    return { frames: state.frames, shifts: state.shifts, stoppedAt: state.stoppedAt };
  };
  window.__UI_MOTION_STABILITY__.post = () => ({
    controls: controlSample(),
    texts: config.text === undefined ? [] : textSample(),
    anchor: anchorSample(),
  });
}

/** Every rule a recording of one transition breaks, as readable lines. */
function judge(frames, shifts, stoppedAt, post) {
  const problems = [];
  if (frames.length < 3) return ["fewer than three animation frames were recorded"];
  // A control may enter once and stay (a route's own header, a camera slot resolving) or leave
  // once and stay gone (a panel closing). It may never blink: present, absent, present again.
  const allKeys = [...new Set(frames.flatMap((frame) => frame.controls.map((control) => control.key)))];
  for (const key of allKeys) {
    const present = frames.map((frame) => frame.controls.some((control) => control.key === key));
    const first = present.indexOf(true);
    const last = present.lastIndexOf(true);
    if (first < 0) continue;
    for (let index = first + 1; index < last; index += 1) {
      if (!present[index]) {
        problems.push(`frame ${index}: ${key} vanished and came back`);
        break;
      }
    }
  }

  const first = new Map(frames[0].controls.map((control) => [control.key, control]));
  const last = new Map(frames.at(-1).controls.map((control) => [control.key, control]));
  for (const [key, from] of first) {
    const to = last.get(key);
    if (to === undefined) continue;
    const low = Math.min(from.x, to.x) - TOLERANCE_PX;
    const high = Math.max(from.x, to.x) + TOLERANCE_PX;
    const lowY = Math.min(from.y, to.y) - TOLERANCE_PX;
    const highY = Math.max(from.y, to.y) + TOLERANCE_PX;
    const wholeBefore = from.ratio > 0.95;
    const wholeAfter = to.ratio > 0.95;
    let previousX = from.x;
    let previousY = from.y;
    for (let index = 1; index < frames.length - 2; index += 1) {
      const control = frames[index].controls.find((entry) => entry.key === key);
      if (control === undefined) {
        problems.push(`frame ${index}: ${key} vanished`);
        continue;
      }
      if (control.x < low || control.x > high) {
        problems.push(`frame ${index}: ${key} at x ${Math.round(control.x)} outside ${Math.round(from.x)}..${Math.round(to.x)}`);
      } else if ((to.x - from.x) * (control.x - previousX) < -TOLERANCE_PX * Math.abs(to.x - from.x)) {
        problems.push(`frame ${index}: ${key} moved back in x (${Math.round(previousX)} -> ${Math.round(control.x)})`);
      }
      if (control.y < lowY || control.y > highY) {
        problems.push(`frame ${index}: ${key} at y ${Math.round(control.y)} outside ${Math.round(from.y)}..${Math.round(to.y)}`);
      } else if ((to.y - from.y) * (control.y - previousY) < -TOLERANCE_PX * Math.abs(to.y - from.y)) {
        problems.push(`frame ${index}: ${key} moved back in y (${Math.round(previousY)} -> ${Math.round(control.y)})`);
      }
      previousX = control.x;
      previousY = control.y;
      if (wholeBefore && wholeAfter) {
        const unavoidable = !Number.isFinite(control.clipWidth) || control.clipWidth < control.width + 4;
        if (!unavoidable && control.ratio < Math.min(from.ratio, to.ratio) - 0.25) {
          problems.push(`frame ${index}: ${key} clipped (${Math.round(control.ratio * 100)}% visible in a ${Math.round(control.clipWidth)}px frame)`);
        }
      }
    }
  }

  // Header and footer chrome is never cut by a moving frame: a control inside a hard clip
  // (`overflow: hidden`/`clip`) stays whole while that frame is wider than the control, except in
  // the first and last frames where the clip is still opening or has closed onto its trigger.
  const reportedClip = new Set();
  for (let index = 3; index < frames.length - 3; index += 1) {
    for (const control of frames[index].controls) {
      if (reportedClip.has(control.key)) continue;
      if (control.hardRatio > 0.95) continue;
      // A frame closing into its trigger is smaller than the control plus its inset: no
      // arrangement can keep it whole there (the control leaves with the panel's edge).
      if (!Number.isFinite(control.hardClipWidth) || control.hardClipWidth < control.width + 48) continue;
      reportedClip.add(control.key);
      problems.push(`frame ${index}: ${control.key} cut to ${Math.round(control.hardRatio * 100)}% by ${control.clipSource} (${Math.round(control.hardClipWidth)}px; x ${Math.round(control.screen.left)}..${Math.round(control.screen.right)} in ${Math.round(control.hardClip?.left ?? -1)}..${Math.round(control.hardClip?.right ?? -1)}; ${(control.chain ?? []).map((node) => `${node.part ?? node.cls}@${Math.round(node.left)}..${Math.round(node.right)}`).join(" > ")}`);
    }
  }

  // A text block's layout may change once (the transition's own layout) and must never change
  // back or reflow repeatedly.
  const textFirst = new Map(frames[0].texts.map((text) => [text.key, text]));
  for (let index = 1; index < frames.length; index += 1) {
    for (const text of frames[index].texts) {
      const from = textFirst.get(text.key);
      if (from === undefined) continue;
      const sizes = new Set();
      for (let at = 0; at <= index; at += 1) {
        const sample = frames[at].texts.find((entry) => entry.key === text.key);
        if (sample === undefined) continue;
        sizes.add(`${Math.round(sample.width / TEXT_TOLERANCE_PX)}x${Math.round(sample.height / TEXT_TOLERANCE_PX)}`);
      }
      if (sizes.size > 2) {
        problems.push(`frame ${index}: ${text.key} reflowed ${sizes.size} times`);
        break;
      }
      if (sizes.size === 2 && from.width === text.width && from.height === text.height) {
        problems.push(`frame ${index}: ${text.key} reflowed and returned`);
        break;
      }
    }
  }

  // Nothing moves once the recording has settled.
  const lastControls = new Map(frames.at(-1).controls.map((control) => [control.key, control]));
  for (const control of post.controls) {
    const before = lastControls.get(control.key);
    if (before === undefined) continue;
    if (Math.abs(control.x - before.x) > POST_TOLERANCE_PX || Math.abs(control.y - before.y) > POST_TOLERANCE_PX ||
      Math.abs(control.width - before.width) > POST_TOLERANCE_PX || Math.abs(control.height - before.height) > POST_TOLERANCE_PX) {
      problems.push(`after the transition: ${control.key} moved or resized`);
    }
  }
  const lastTexts = new Map(frames.at(-1).texts.map((text) => [text.key, text]));
  for (const text of post.texts) {
    const before = lastTexts.get(text.key);
    if (before === undefined) continue;
    if (Math.abs(text.width - before.width) > TEXT_TOLERANCE_PX * 2 || Math.abs(text.height - before.height) > TEXT_TOLERANCE_PX * 2) {
      problems.push(`after the transition: ${text.key} reflowed`);
    }
  }
  for (const shift of shifts) {
    if (shift.at > stoppedAt && !shift.input && shift.value > 0.1) {
      problems.push(`after the transition: a layout shift of ${shift.value.toFixed(2)}`);
    }
  }

  // A timeline's own anchor: the first row under the reader stays at the same place through a
  // history load, and the same frame's scrollTop never jumps backwards while pinned.
  const anchors = frames.map((frame) => frame.anchor).filter((anchor) => anchor !== null);
  if (anchors.length > 1) {
    const firstAnchor = anchors[0];
    const lastAnchor = anchors.at(-1);
    const scrolls = anchors.map((anchor) => anchor.scrollTop).filter((value) => value !== null);
    for (let index = 1; index < anchors.length - 1; index += 1) {
      if (Math.abs(anchors[index].y - firstAnchor.y) > 2) {
        problems.push(`frame ${index}: the reader's anchor moved from y ${Math.round(firstAnchor.y)} to ${Math.round(anchors[index].y)}`);
        break;
      }
    }
    if (scrolls.length > 1 && lastAnchor.scrollTop !== null) {
      for (let index = 1; index < scrolls.length - 1; index += 1) {
        if (scrolls[index] < scrolls[index - 1] - 2) {
          problems.push(`frame ${index}: the timeline scrolled backwards (${Math.round(scrolls[index - 1])} -> ${Math.round(scrolls[index])})`);
          break;
        }
      }
    }
  }
  return [...new Set(problems)];
}

function contextWatch() {
  return [
    '[data-scope="shell"][data-part="stage-header"]',
    '[data-scope="shell"][data-part="context"] header',
    '[data-scope="shell"][data-part="context"] [data-part="header"]',
  ];
}

function sheetWatch() {
  return [
    '[data-scope="shell"][data-part="stage-header"]',
    '[data-scope="sheet"][data-part="header"]',
  ];
}

/** Every case: what to open, what to press, and which chrome is watched. */
const DESKTOP_CASES = [
  {
    name: "context-close",
    route: CHANNEL_ROUTE,
    async setup() { await settle(this.page); },
    async action() { await click(this.page, '[data-tool="members"] button'); },
    watch: contextWatch(),
    text: ['[data-scope="shell"][data-part="stage-header"]'],
    recordMs: 900,
  },
  {
    name: "context-open",
    route: CHANNEL_ROUTE,
    async setup() {
      await click(this.page, '[data-tool="members"] button');
      await settle(this.page);
    },
    async action() { await click(this.page, '[data-tool="members"] button'); },
    watch: contextWatch(),
    text: ['[data-scope="shell"][data-part="stage-header"]'],
    recordMs: 900,
  },
  {
    name: "context-swap",
    route: CHANNEL_ROUTE,
    async setup() { await settle(this.page); },
    async action() { await click(this.page, '[data-tool="shared"] button'); },
    watch: contextWatch(),
    recordMs: 800,
  },
  {
    name: "nav-category",
    route: CHANNEL_ROUTE,
    async setup() { await settle(this.page); },
    async action() {
      await this.page.locator('[data-scope="shell"][data-part="nav"] .hub-scope-disclosure .hub-part-trigger').first().click();
    },
    watch: ['[data-scope="shell"][data-part="nav"]'],
    recordMs: 500,
  },
  {
    name: "context-overlay-open",
    viewport: { width: 1100, height: 800 },
    route: CHANNEL_ROUTE,
    async action() { await click(this.page, '[data-shell-part="context-toggle"]'); },
    watch: sheetWatch(),
    text: ['[data-scope="sheet"][data-part="header"]'],
    recordMs: 900,
  },
  {
    name: "context-overlay-close",
    viewport: { width: 1100, height: 800 },
    route: CHANNEL_ROUTE,
    async setup() {
      await click(this.page, '[data-shell-part="context-toggle"]');
      await settle(this.page);
    },
    async action() { await click(this.page, '[data-shell-part="context-toggle"]'); },
    watch: sheetWatch(),
    text: ['[data-scope="sheet"][data-part="header"]'],
    recordMs: 900,
  },
  {
    name: "account-menu-open",
    route: "/home",
    async action() { await click(this.page, "[data-account-menu-trigger]"); },
    watch: ['[data-scope="menu"][data-part="content"]', '[data-scope="identity-strip"]'],
    text: ['[data-scope="menu"][data-part="content"]'],
    recordMs: 500,
  },
  {
    name: "emoji-popover-open",
    route: CHANNEL_ROUTE,
    async action() { await click(this.page, '[data-scope="composer"] button[aria-label*="Emoji"]'); },
    watch: ['[data-scope="popover"][data-part="content"]', '[data-scope="composer"]'],
    text: ['[data-scope="composer"]'],
    recordMs: 500,
  },
  {
    name: "dialog-open",
    route: "/home",
    async action() { await this.page.keyboard.press("Control+/"); },
    watch: ['[data-scope="dialog"][data-part="content"]'],
    text: ['[data-scope="dialog"][data-part="content"]'],
    recordMs: 600,
  },
  {
    name: "dialog-close",
    route: "/home",
    async setup() {
      await this.page.keyboard.press("Control+/");
      await this.page.locator('[data-scope="dialog"][data-part="content"]').waitFor({ state: "visible", timeout: 5_000 });
      await this.page.waitForTimeout(400);
    },
    async action() { await this.page.keyboard.press("Escape"); },
    watch: ['[data-scope="dialog"][data-part="content"]'],
    recordMs: 500,
  },
  {
    name: "route-space-to-dm",
    route: CHANNEL_ROUTE,
    // The camera capability probe resolves a moment after boot; a header slot that depends on it
    // belongs to that resolution, not to the route's own entrance.
    async setup() { await this.page.waitForTimeout(1_500); },
    async action() { await this.page.evaluate((route) => window.__HUB_PREVIEW__.navigate(route), DM_ROUTE); },
    watch: ['[data-scope="shell"][data-part="stage-header"]'],
    text: ['[data-scope="shell"][data-part="stage-header"]'],
    recordMs: 1_500,
  },
  {
    name: "route-dm-to-settings",
    route: DM_ROUTE,
    async action() { await this.page.evaluate(() => window.__HUB_PREVIEW__.navigate("/settings")); },
    watch: ['[data-scope="shell"][data-part="stage-header"]'],
    recordMs: 1_500,
  },
  {
    name: "look-switch",
    route: CHANNEL_ROUTE,
    async action() {
      const current = await this.page.evaluate(() => window.__HUB_PREVIEW__.lookId());
      const next = LOOK_IDS[(LOOK_IDS.indexOf(current) + 1) % LOOK_IDS.length];
      await this.page.evaluate((look) => window.__HUB_PREVIEW__.setLook(look), next);
    },
    watch: ['[data-scope="shell"][data-part="stage-header"]', '[data-scope="shell"][data-part="context"]'],
    text: ['[data-scope="shell"][data-part="stage-header"]'],
    recordMs: 1_200,
  },
  {
    name: "toast",
    route: "/home",
    async action() { await this.page.evaluate(() => window.__HUB_PREVIEW__.toast("Motion probe toast")); },
    watch: ['[data-scope="toast"]'],
    text: ['[data-scope="toast"]'],
    recordMs: 600,
  },
  {
    name: "composer-reply",
    route: CHANNEL_ROUTE,
    async setup() {
      await settle(this.page);
      await this.page.locator('[data-scope="message-row"][data-part="row"]').last().hover();
    },
    async action() {
      await this.page.locator('[data-scope="message-row"][data-part="toolbar"] button[aria-label="Reply"]').last().click();
    },
    watch: ['[data-scope="composer"] [data-part="bar"]'],
    recordMs: 800,
  },
  {
    name: "composer-grow",
    route: CHANNEL_ROUTE,
    async setup() { await settle(this.page); },
    async action() {
      const composer = this.page.locator('form[data-scope="composer"] textarea').first();
      await composer.fill("one\\ntwo\\nthree\\nfour");
    },
    watch: ['[data-scope="composer"] [data-part="bar"]'],
    text: ['[data-scope="composer"] [data-part="bar"]'],
    recordMs: 500,
  },
  {
    name: "call-expand",
    route: LOUNGE_ROUTE,
    async setup() {
      await click(this.page, 'button[aria-label="Join voice channel Lounge"]');
      await this.page.waitForTimeout(900);
      await this.page.evaluate(() => window.__HUB_PREVIEW__.navigate("/home"));
      await this.page.waitForSelector("[data-call-strip]", { timeout: 10_000 });
      await settle(this.page);
    },
    async action() { await click(this.page, ".call-strip-summary"); },
    watch: ['[data-call-strip]', '[data-call-expansion]', '[data-scope="shell"][data-part="stage-header"]'],
    recordMs: 1_500,
  },
  {
    name: "message-arrival",
    route: CHANNEL_ROUTE,
    async setup() { await settle(this.page); },
    async action() {
      await this.page.evaluate(async ({ spaceId, channelId }) => {
        await window.__HUB_PREVIEW__.backend.invoke("scoped_send_message", {
          spaceId, channelId, text: `arrival probe ${Date.now()}`,
        });
      }, { spaceId: TOKYO, channelId: GENERAL });
    },
    watch: ['[data-scope="composer"]', '[data-scope="shell"][data-part="stage-header"]'],
    scroll: '[data-scope="timeline"][data-part="viewport"]',
    recordMs: 1_000,
  },
  {
    name: "history-load",
    route: CHANNEL_ROUTE,
    async setup() {
      await settle(this.page);
      await this.page.evaluate(() => {
        const viewport = document.querySelector('[data-scope="timeline"][data-part="viewport"]');
        if (viewport !== null) viewport.scrollTop = 220;
      });
      await this.page.waitForTimeout(200);
    },
    async action() {
      await this.page.evaluate(() => {
        const viewport = document.querySelector('[data-scope="timeline"][data-part="viewport"]');
        if (viewport !== null) viewport.scrollTop = 0;
      });
    },
    watch: ['[data-scope="composer"]', '[data-scope="shell"][data-part="stage-header"]'],
    anchor: '[data-scope="timeline"][data-part="viewport"] [data-scope="message-row"][data-part="row"]:first-of-type',
    scroll: '[data-scope="timeline"][data-part="viewport"]',
    recordMs: 1_800,
  },
  {
    name: "skeleton-messages",
    route: CHANNEL_ROUTE,
    params: "delay=1500",
    async action() { await this.page.waitForTimeout(100); },
    watch: ['[data-scope="composer"]'],
    recordMs: 2_400,
  },
  {
    name: "unread-divider",
    route: TRIP_ROUTE,
    async setup() { await settle(this.page); },
    async action() {
      await this.page.evaluate(() => {
        const viewport = document.querySelector('[data-scope="timeline"][data-part="viewport"]');
        if (viewport !== null) viewport.scrollTop = viewport.scrollHeight;
      });
    },
    watch: ['[data-scope="composer"]'],
    scroll: '[data-scope="timeline"][data-part="viewport"]',
    recordMs: 1_000,
  },
];

const PHONE_CASES = [
  {
    name: "phone-drawer-open",
    route: CHANNEL_ROUTE,
    async action() { await swipeOpenDrawer(this.page); },
    watch: [".mobile-header", '.mobile-drawer[data-side="left"]'],
    text: [".mobile-header", '.mobile-drawer[data-side="left"] .mobile-drawer-heading'],
    recordMs: 800,
  },
  {
    name: "phone-drawer-close",
    route: CHANNEL_ROUTE,
    async setup() { await swipeOpenDrawer(this.page); },
    async action() { await click(this.page, '.mobile-drawer[data-side="left"] .mobile-drawer-heading button'); },
    watch: [".mobile-header", '.mobile-drawer[data-side="left"]'],
    recordMs: 800,
  },
  {
    name: "phone-context-open",
    route: CHANNEL_ROUTE,
    async action() { await click(this.page, '[data-mobile-action="right"]'); },
    watch: [".mobile-header", '.mobile-drawer[data-side="right"]'],
    text: ['.mobile-drawer[data-side="right"] .mobile-drawer-heading'],
    recordMs: 800,
  },
  {
    name: "phone-context-close",
    route: CHANNEL_ROUTE,
    async setup() {
      await click(this.page, '[data-mobile-action="right"]');
      await this.page.waitForTimeout(500);
    },
    async action() { await click(this.page, '.mobile-drawer[data-side="right"] .mobile-drawer-heading button'); },
    watch: [".mobile-header", '.mobile-drawer[data-side="right"]'],
    recordMs: 800,
  },
  {
    name: "phone-route-push",
    route: "/messages",
    async action() { await this.page.evaluate((route) => window.__HUB_PREVIEW__.navigate(route), DM_ROUTE); },
    watch: [".mobile-header"],
    text: [".mobile-header"],
    recordMs: 1_500,
  },
  {
    name: "phone-route-pop",
    route: DM_ROUTE,
    async action() { await this.page.evaluate(() => window.__HUB_PREVIEW__.navigate("/messages")); },
    watch: [".mobile-header"],
    text: [".mobile-header"],
    recordMs: 700,
  },
  {
    name: "phone-emoji-sheet",
    route: CHANNEL_ROUTE,
    async action() { await click(this.page, '[data-scope="composer"] button[aria-label*="Emoji"]'); },
    watch: [".mobile-header", ".mobile-emoji-sheet"],
    text: [".mobile-emoji-sheet"],
    recordMs: 600,
  },
  {
    name: "phone-account-sheet",
    scenario: "accounts-two",
    route: "/home",
    async setup() {
      await this.page.evaluate(() => window.__HUB_PREVIEW__.navigate("/home"));
      await this.page.waitForSelector("[data-mobile-account-trigger]", { state: "visible", timeout: 10_000 });
    },
    async action() { await click(this.page, "[data-mobile-account-trigger]"); },
    watch: [".mobile-header", ".mobile-menu-sheet", '[data-scope="accounts"][data-part="choice-panel"]'],
    text: ["[data-scope='accounts'][data-part='choice-panel']"],
    recordMs: 600,
  },
  {
    name: "phone-composer-grow",
    route: CHANNEL_ROUTE,
    async action() {
      const composer = this.page.locator('form[data-scope="composer"] textarea').first();
      await composer.fill("one\\ntwo\\nthree\\nfour");
    },
    watch: ['[data-scope="composer"] [data-part="bar"]'],
    text: ['[data-scope="composer"] [data-part="bar"]'],
    recordMs: 600,
  },
  {
    name: "phone-attachment-tray",
    route: CHANNEL_ROUTE,
    async action() {
      await this.page.locator('form[data-scope="composer"] input[type="file"]').first()
        .setInputFiles(path.join(desktopDir, "target", "ui-sweep", "tray.png"));
    },
    watch: ['[data-scope="composer"] [data-part="bar"]', '[data-scope="composer"] [data-part="attachments"]'],
    text: ['[data-scope="composer"] [data-part="attachments"]'],
    recordMs: 900,
  },
  {
    name: "phone-skeleton",
    route: CHANNEL_ROUTE,
    params: "delay=1500",
    async action() { await this.page.waitForTimeout(100); },
    watch: ['[data-scope="composer"]'],
    recordMs: 2_400,
  },
];

const cases = (widthOption === "phone" ? PHONE_CASES.map((entry) => ({ ...entry, width: "phone" }))
  : widthOption === "desktop" ? DESKTOP_CASES.map((entry) => ({ ...entry, width: "desktop" }))
  : [
    ...DESKTOP_CASES.map((entry) => ({ ...entry, width: "desktop" })),
    ...PHONE_CASES.map((entry) => ({ ...entry, width: "phone" })),
  ]).filter((entry) => caseOption === "all" || caseOption.split(",").includes(entry.name));

async function open(page, look, entry) {
  const params = new URLSearchParams({ look, route: entry.route, quality: "full", locale: "en" });
  if (entry.scenario !== undefined) params.set("scenario", entry.scenario);
  if (entry.width === "phone") params.set("chatMode", "spaces");
  if (entry.params !== undefined) {
    for (const [key, value] of new URLSearchParams(entry.params)) params.set(key, value);
  }
  await page.goto(`${origin}/?${params}`);
  await page.waitForFunction(() => window.__HUB_PREVIEW__?.ready);
  await page.evaluate(() => window.__HUB_PREVIEW__.ready);
  await page.waitForTimeout(300);
}

const server = await startServer();
let browser;
let failures = 0;
let checks = 0;
try {
  browser = await chromium.launch({ channel: "msedge", headless: true });
  for (const look of looks) {
    for (const entry of cases) {
      const phone = entry.width === "phone";
      const context = await browser.newContext({
        viewport: entry.viewport ?? (phone ? { width: 390, height: 844 } : { width: 1440, height: 900 }),
        ...(phone ? { userAgent: MOBILE_USER_AGENT, isMobile: true, hasTouch: true } : {}),
        locale: "en-US", timezoneId: "UTC",
      });
      const page = await context.newPage();
      const state = { page };
      try {
        await open(page, look, entry);
        if (entry.setup !== undefined) await entry.setup.call(state);
        await settle(page);
        await page.evaluate(installRecorder, {
          watch: entry.watch, text: entry.text, anchor: entry.anchor, scroll: entry.scroll,
        });
        await entry.action.call(state);
        await page.waitForTimeout(entry.recordMs ?? 800);
        const { frames, shifts, stoppedAt } = await page.evaluate(() => window.__UI_MOTION_STABILITY__.stop());
        await page.waitForTimeout(400);
        const post = await page.evaluate(() => window.__UI_MOTION_STABILITY__.post());
        const problems = judge(frames, shifts, stoppedAt, post);
        const label = `${look} ${entry.name} (${frames.length} frames)`;
        checks += 1;
        if (problems.length === 0) console.log(`ok   ${label}`);
        else {
          failures += 1;
          console.log(`FAIL ${label}\n  ${problems.slice(0, 8).join("\n  ")}`);
        }
      } catch (error) {
        failures += 1;
        checks += 1;
        console.log(`FAIL ${look} ${entry.name}: ${String(error).split("\n")[0]}`);
      } finally {
        await page.close();
        await context.close();
      }
    }
  }
} finally {
  await browser?.close();
  spawn("taskkill", ["/T", "/F", "/PID", String(server.pid)], { stdio: "ignore", windowsHide: true });
}
console.log(failures === 0 ? `ui motion stable (${checks} checks)` : `${failures} of ${checks} transition(s) broke the UI's motion`);
process.exitCode = failures === 0 ? 0 : 1;
