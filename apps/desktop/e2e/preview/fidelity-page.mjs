// The in-browser half of fidelity.mjs. Every export here is a plain function
// that playwright serialises into a page (`addInitScript` or `evaluate`), so
// each one is self-contained: no closures over module scope, no imports.
//
// - `installFidelityClock` is the init script: it replaces the page's time
//   sources before any page script runs, so a capture is a pure function of
//   the page and the virtual time it is taken at.
// - `probeElements` and `outlinePage` read the frozen page.
// - `compareImages` runs on a blank page and does the pixel maths with
//   canvases and getImageData (no image library, no npm install).

/**
 * The virtual clock (the init script). Two modes:
 *
 * - `manual`: time stands still at `vt` until `__FID__.advance()` or
 *   `__FID__.step()` moves it. The concept mockups run in this mode from
 *   their first line of script, so their scripted sequences (`later(ms)`,
 *   rAF loops, typing indicators) play in virtual time only.
 * - `follow`: virtual time follows the real clock, so the app can boot (its
 *   router settle wait, backend latency and ready signal all need time to
 *   pass). `__FID__.enterManual()` switches to manual at a chosen moment.
 *
 * What the clock owns: `Date` (constructor, `Date.now`, called as a function),
 * `performance.now`, `setTimeout`/`setInterval` and their clears,
 * `requestAnimationFrame`/`cancelAnimationFrame`, `requestIdleCallback`, and
 * `Math.random` (a seeded mulberry32). In manual mode every CSS animation,
 * CSS transition and Web Animation on the document timeline that is running
 * when first seen is paused and posed at `vt - birth` on every step, where
 * `birth` is the virtual time it was first seen; animations a page itself
 * pauses (a mockup's `#portal` still) are left alone; SMIL (`<animate>`)
 * is posed the same way through each outermost svg's own clock
 * (`pauseAnimations`, `setCurrentTime`). Each step waits one
 * real frame so the browser renders, runs ResizeObserver and paints.
 *
 * `holdIntervals` (the app): intervals do not fire while the clock follows
 * real time and start counting at `enterManual`, so a ticker (the preview's
 * voice speaking set) is in the same state whatever the boot took.
 */
export function installFidelityClock({ manual, epochMs, seed, holdIntervals }) {
  const nativeSetTimeout = window.setTimeout.bind(window);
  const nativeClearTimeout = window.clearTimeout.bind(window);
  const nativeRaf = window.requestAnimationFrame.bind(window);
  const nativePerfNow = performance.now.bind(performance);
  const NativeDate = window.Date;

  const clock = { manual, vt: manual ? 0 : nativePerfNow() };
  const now = () => (clock.manual ? clock.vt : nativePerfNow());

  // A macrotask yield that is not a timer: microtasks, React's scheduler
  // (MessageChannel) and promise chains run in between.
  const channel = new MessageChannel();
  const yielded = [];
  channel.port1.onmessage = () => yielded.shift()?.();
  const yieldTask = () =>
    new Promise((resolve) => {
      yielded.push(resolve);
      channel.port2.postMessage(0);
    });
  const nativeFrame = () => new Promise((resolve) => nativeRaf(resolve));
  const rethrow = (error) =>
    nativeSetTimeout(() => {
      throw error;
    }, 0);

  let state = seed >>> 0;
  Math.random = () => {
    state = (state + 0x6d2b79f5) >>> 0;
    let t = state;
    t = Math.imul(t ^ (t >>> 15), t | 1);
    t ^= t + Math.imul(t ^ (t >>> 7), t | 61);
    return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
  };

  window.Date = new Proxy(NativeDate, {
    construct(target, args, newTarget) {
      return Reflect.construct(target, args.length === 0 ? [epochMs + now()] : args, newTarget);
    },
    apply() {
      return new NativeDate(epochMs + now()).toString();
    },
    get(target, property, receiver) {
      if (property === "now") return () => Math.floor(epochMs + now());
      return Reflect.get(target, property, receiver);
    },
  });
  performance.now = () => now();

  // ---- timers ----
  const timers = new Map();
  let nextTimerId = 1;
  let timerSeq = 0;
  const armNative = (entry) => {
    if (clock.manual || (entry.interval && holdIntervals)) return;
    entry.native = nativeSetTimeout(() => {
      if (!clock.manual && timers.get(entry.id) === entry) fire(entry);
    }, Math.max(0, entry.due - nativePerfNow()));
  };
  const fire = (entry) => {
    if (entry.interval) {
      entry.due += entry.delay;
      entry.seq = ++timerSeq;
      armNative(entry);
    } else {
      timers.delete(entry.id);
    }
    try {
      entry.callback(...entry.args);
    } catch (error) {
      rethrow(error);
    }
  };
  const addTimer = (handler, delay, args, interval) => {
    const callback = typeof handler === "function" ? handler : () => (0, eval)(String(handler));
    const ms = Math.max(interval ? 1 : 0, Number(delay) || 0);
    const entry = { id: nextTimerId++, callback, args, delay: ms, due: now() + ms, interval, seq: ++timerSeq };
    timers.set(entry.id, entry);
    armNative(entry);
    return entry.id;
  };
  const clearTimer = (id) => {
    const entry = timers.get(id);
    if (entry === undefined) return;
    timers.delete(id);
    if (entry.native !== undefined) nativeClearTimeout(entry.native);
  };
  window.setTimeout = (handler, delay, ...args) => addTimer(handler, delay, args, false);
  window.setInterval = (handler, delay, ...args) => addTimer(handler, delay, args, true);
  window.clearTimeout = clearTimer;
  window.clearInterval = clearTimer;
  window.requestIdleCallback = (callback) =>
    addTimer(() => callback({ didTimeout: false, timeRemaining: () => 50 }), 1, [], false);
  window.cancelIdleCallback = clearTimer;

  // ---- animation frames ----
  let frameQueue = new Map();
  let nextFrameId = 1;
  let pumpArmed = false;
  const runFrame = (timestamp) => {
    const batch = frameQueue;
    frameQueue = new Map();
    for (const callback of batch.values()) {
      try {
        callback(timestamp);
      } catch (error) {
        rethrow(error);
      }
    }
  };
  const pump = (timestamp) => {
    pumpArmed = false;
    if (!clock.manual) runFrame(timestamp);
  };
  window.requestAnimationFrame = (callback) => {
    const id = nextFrameId++;
    frameQueue.set(id, callback);
    if (!clock.manual && !pumpArmed) {
      pumpArmed = true;
      nativeRaf(pump);
    }
    return id;
  };
  window.cancelAnimationFrame = (id) => {
    frameQueue.delete(id);
  };

  // ---- animations ----
  const tracked = new WeakMap();
  /**
   * Poses every document-timeline animation at virtual time. With `defer`,
   * the ones seen for the first time are paused but left unposed (their
   * birth is set later by `rebase`).
   */
  const poseAnimations = (defer = false) => {
    // SMIL runs on each outermost <svg>'s own timeline, outside getAnimations().
    for (const element of document.querySelectorAll("animate, animateTransform, animateMotion, set")) {
      let root = element.ownerSVGElement;
      while (root?.ownerSVGElement) root = root.ownerSVGElement;
      if (!root) continue;
      let record = tracked.get(root);
      if (record === undefined) {
        record = { birth: defer ? null : clock.vt, done: false, smil: true };
        tracked.set(root, record);
        root.pauseAnimations();
      }
    }
    for (const root of document.querySelectorAll("svg")) {
      const record = tracked.get(root);
      if (record?.smil && record.birth !== null) root.setCurrentTime(Math.max(0, clock.vt - record.birth) / 1000);
    }
    for (const animation of document.getAnimations()) {
      let record = tracked.get(animation);
      if (record === undefined) {
        const ours = animation.timeline === document.timeline && animation.playState === "running";
        record = ours ? { birth: defer ? null : clock.vt, done: false } : null;
        tracked.set(animation, record);
        if (record !== null) animation.pause();
      }
      if (record === null || record.done || record.birth === null) continue;
      const rate = animation.playbackRate;
      const local = (clock.vt - record.birth) * rate;
      const end = animation.effect?.getComputedTiming().endTime ?? Infinity;
      if (rate > 0 && Number.isFinite(end) && local >= end) {
        record.done = true;
        animation.finish();
      } else {
        animation.currentTime = Math.max(0, local);
      }
    }
  };

  const runDueTimers = async (until) => {
    for (let guard = 0; guard < 10_000; guard += 1) {
      let next = null;
      for (const entry of timers.values()) {
        if (entry.due > until) continue;
        if (next === null || entry.due < next.due || (entry.due === next.due && entry.seq < next.seq)) {
          next = entry;
        }
      }
      if (next === null) return;
      if (next.due > clock.vt) clock.vt = next.due;
      fire(next);
      await yieldTask();
    }
  };

  /**
   * One virtual frame: due timers in order, then the frame's rAF callbacks,
   * then the animation poses; with `render`, a real rendering frame too
   * (layout, ResizeObserver, paint).
   */
  const step = async (dt, render = true) => {
    const target = clock.vt + dt;
    await runDueTimers(target);
    clock.vt = target;
    runFrame(clock.vt);
    await yieldTask();
    poseAnimations();
    if (render) await nativeFrame();
  };

  const collectMediaUrls = () => {
    const urls = new Set();
    const pattern = /url\(\s*(['"]?)(.*?)\1\s*\)/g;
    for (const element of document.querySelectorAll("*")) {
      for (const pseudo of [null, "::before", "::after"]) {
        const style = getComputedStyle(element, pseudo);
        for (const value of [style.backgroundImage, style.maskImage, style.borderImageSource]) {
          if (value === undefined || value === "none" || !value.includes("url(")) continue;
          for (const match of value.matchAll(pattern)) {
            if (match[2] !== "" && !match[2].startsWith("#")) urls.add(match[2]);
          }
        }
      }
    }
    return [...urls];
  };

  Object.defineProperty(window, "__FID__", {
    enumerable: false,
    value: {
      now: () => clock.vt,
      get manual() {
        return clock.manual;
      },
      /**
       * Manual mode only: runs `ms` of virtual time in frames of `dt`,
       * rendering every `renderEvery`-th frame and the last one (a software
       * raster of a heavy mockup costs far more than the frame itself).
       */
      async advance(ms, dt, renderEvery) {
        poseAnimations();
        const frames = Math.round(ms / dt);
        for (let index = 0; index < frames; index += 1) {
          await step(dt, index === frames - 1 || index % renderEvery === renderEvery - 1);
        }
      },
      step,
      /**
       * Follow to manual: stops the clock where it is and runs frames until
       * no one-shot timer is due within `quietMs` (the mocked backend's
       * in-flight answers have landed; intervals are ignored), at most
       * `maxFrames`. Every animation that was already running is then posed
       * exactly `ageMs` old, as if it had started at the page's virtual 0,
       * whatever the real boot took. Returns the frames run.
       */
      async enterManual(dt, ageMs, quietMs, maxFrames) {
        clock.vt = nativePerfNow();
        clock.manual = true;
        // Held intervals start now, so how long the boot took does not change how often they fired.
        if (holdIntervals) for (const entry of timers.values()) if (entry.interval) entry.due = clock.vt + entry.delay;
        const existing = [...document.getAnimations(), ...document.querySelectorAll("svg")];
        poseAnimations(true);
        let frames = 0;
        const busy = () => [...timers.values()].some((entry) => !entry.interval && entry.due <= clock.vt + quietMs);
        while (frames < maxFrames && busy()) {
          await step(dt);
          frames += 1;
        }
        for (const animation of existing) {
          const record = tracked.get(animation);
          if (record !== null && record !== undefined && record.birth === null) record.birth = clock.vt - ageMs;
        }
        poseAnimations();
        await nativeFrame();
        return frames;
      },
      /** Resolves when `predicate()` holds, checked once per real frame; rejects after `timeoutMs`. */
      until(predicate, timeoutMs) {
        const start = nativePerfNow();
        return new Promise((resolve, reject) => {
          const check = () => {
            let ok = false;
            try {
              ok = Boolean(predicate());
            } catch {
              ok = false;
            }
            if (ok) resolve(true);
            else if (nativePerfNow() - start > timeoutMs) reject(new Error(`timed out after ${timeoutMs} ms`));
            else nativeRaf(check);
          };
          check();
        });
      },
      /** Fonts loaded, every <img> and CSS image decoded, then one real frame so they are painted. */
      async settleMedia() {
        await document.fonts.ready;
        const decode = (image) => image.decode().catch(() => undefined);
        const images = Array.from(document.images).filter((image) => image.src !== "");
        await Promise.all([
          ...images.map(decode),
          ...collectMediaUrls().map((url) => {
            const image = new Image();
            image.src = url;
            return decode(image);
          }),
        ]);
        await document.fonts.ready;
        // Two real frames: the second paints whatever the first invalidated.
        await nativeFrame();
        await nativeFrame();
        return { images: images.length, fonts: document.fonts.size };
      },
      pendingTimers: () => timers.size,
    },
  });
}

/**
 * The app's second init script: `window.__FID_READY__` resolves with the
 * preview's own `ready` promise (src/dev/previewControls.ts) the moment the
 * preview publishes it. `window.__HUB_PREVIEW__` does not exist yet at
 * `load` (the preview entry is a dynamic import), so a setter on it is the
 * event to wait on.
 */
export function watchPreviewReady() {
  let current;
  let publish;
  const ready = new Promise((resolve) => {
    publish = resolve;
  });
  Object.defineProperty(window, "__HUB_PREVIEW__", {
    configurable: true,
    enumerable: true,
    get: () => current,
    set: (value) => {
      current = value;
      if (value?.ready !== undefined) publish(value.ready);
    },
  });
  Object.defineProperty(window, "__FID_READY__", { enumerable: false, value: ready.then((inner) => inner) });
}

/**
 * Reads each selector's first match on the frozen page: its box, the
 * computed styles fidelity.mjs compares (colours resolved to RGBA through a
 * canvas, so `color(srgb ...)`, `oklch(...)` and named colours all land in
 * one space), parsed shadows and borders, the effective corner radii, and
 * the `:nth-child` path to the first descendant that holds text of its own
 * (fidelity.mjs asks CDP which platform font rendered it).
 */
export function probeElements(selectors) {
  const canvas = document.createElement("canvas");
  canvas.width = 1;
  canvas.height = 1;
  const context = canvas.getContext("2d", { willReadFrequently: true });
  const rgba = (value) => {
    const text = String(value).trim();
    if (text === "" || text === "none") return null;
    if (text === "transparent") return [0, 0, 0, 0];
    const direct = text.match(/^rgba?\(\s*([\d.]+)[\s,]+([\d.]+)[\s,]+([\d.]+)(?:[\s,/]+([\d.]+)(%?))?\s*\)$/);
    if (direct !== null) {
      const alpha = direct[4] === undefined ? 1 : Number(direct[4]) / (direct[5] === "%" ? 100 : 1);
      return [Number(direct[1]), Number(direct[2]), Number(direct[3]), alpha];
    }
    const srgb = text.match(/^color\(srgb\s+([\d.e-]+)\s+([\d.e-]+)\s+([\d.e-]+)(?:\s*\/\s*([\d.]+)(%?))?\s*\)$/);
    if (srgb !== null) {
      const alpha = srgb[4] === undefined ? 1 : Number(srgb[4]) / (srgb[5] === "%" ? 100 : 1);
      return [Number(srgb[1]) * 255, Number(srgb[2]) * 255, Number(srgb[3]) * 255, alpha];
    }
    context.clearRect(0, 0, 1, 1);
    context.fillStyle = "#000";
    context.fillStyle = text;
    context.fillRect(0, 0, 1, 1);
    const [r, g, b, a] = context.getImageData(0, 0, 1, 1).data;
    return [r, g, b, a / 255];
  };
  /** Splits on top-level commas (not inside parentheses). */
  const splitTop = (text) => {
    const parts = [];
    let depth = 0;
    let start = 0;
    for (let index = 0; index < text.length; index += 1) {
      const char = text[index];
      if (char === "(") depth += 1;
      else if (char === ")") depth -= 1;
      else if (char === "," && depth === 0) {
        parts.push(text.slice(start, index).trim());
        start = index + 1;
      }
    }
    parts.push(text.slice(start).trim());
    return parts.filter((part) => part !== "");
  };
  const colorToken = new RegExp(
    [
      String.raw`(rgba?\([^)]*\)`,
      String.raw`color\([^)]*\)`,
      String.raw`oklch\([^)]*\)`,
      String.raw`oklab\([^)]*\)`,
      String.raw`lab\([^)]*\)`,
      String.raw`lch\([^)]*\)`,
      String.raw`hsla?\([^)]*\)`,
      String.raw`#[0-9a-fA-F]{3,8}\b`,
      String.raw`\btransparent\b`,
      String.raw`\bcurrentcolor\b)`,
    ].join("|"),
  );
  const shadows = (value) => {
    if (value === "none") return [];
    return splitTop(value).map((layer) => {
      const color = layer.match(colorToken);
      const rest = (color === null ? layer : layer.replace(color[0], " ")).trim();
      const inset = /\binset\b/.test(rest);
      const lengths = rest.replace(/\binset\b/, " ").trim().split(/\s+/).filter(Boolean).map((token) => parseFloat(token));
      const [x = 0, y = 0, blur = 0, spread = 0] = lengths;
      return { inset, x, y, blur, spread, color: color === null ? null : rgba(color[0]) };
    });
  };
  const gradientColors = (value) => {
    if (value === "none") return { kinds: [], colors: [] };
    const layers = splitTop(value);
    const kinds = layers.map((layer) => layer.slice(0, layer.indexOf("(")).trim() || layer);
    const colors = [];
    const all = new RegExp(colorToken.source, "g");
    for (const layer of layers) {
      if (layer.startsWith("url(")) continue;
      for (const match of layer.matchAll(all)) colors.push(rgba(match[0]));
    }
    return { kinds, colors };
  };
  const radius = (value, width, height) => {
    const first = String(value).trim().split(/\s+/)[0] ?? "0px";
    const px = first.endsWith("%") ? (parseFloat(first) / 100) * width : parseFloat(first) || 0;
    return Math.min(px, width / 2, height / 2);
  };
  const textPath = (element) => {
    const hasOwnText = (node) =>
      Array.from(node.childNodes).some((child) => child.nodeType === Node.TEXT_NODE && child.textContent.trim() !== "");
    const queue = [{ node: element, path: [] }];
    while (queue.length > 0) {
      const { node, path } = queue.shift();
      if (hasOwnText(node)) return { path, text: node.textContent.trim().replace(/\s+/g, " ").slice(0, 48) };
      if (path.length >= 8) continue;
      Array.from(node.children).forEach((child, index) => queue.push({ node: child, path: [...path, index + 1] }));
    }
    return null;
  };
  const sides = ["Top", "Right", "Bottom", "Left"];
  return selectors.map((selector) => {
    let element = null;
    let count = 0;
    try {
      element = document.querySelector(selector);
      count = document.querySelectorAll(selector).length;
    } catch (error) {
      return { selector, error: `invalid selector: ${error.message}` };
    }
    if (element === null) return { selector, found: false };
    const rect = element.getBoundingClientRect();
    const style = getComputedStyle(element);
    const text = textPath(element);
    const width = rect.width;
    const height = rect.height;
    return {
      selector,
      found: true,
      count,
      visible: width > 0 && height > 0 && style.visibility !== "hidden" && style.display !== "none",
      box: { x: rect.x, y: rect.y, width, height },
      style: {
        fontFamily: style.fontFamily,
        fontSize: parseFloat(style.fontSize),
        fontWeight: Number(style.fontWeight),
        lineHeight: style.lineHeight === "normal" ? "normal" : parseFloat(style.lineHeight),
        letterSpacing: style.letterSpacing === "normal" ? 0 : parseFloat(style.letterSpacing),
        color: rgba(style.color),
        backgroundColor: rgba(style.backgroundColor),
        background: gradientColors(style.backgroundImage),
        radius: ["TopLeft", "TopRight", "BottomRight", "BottomLeft"].map((corner) =>
          radius(style[`border${corner}Radius`], width, height),
        ),
        border: sides.map((side) => ({
          width: parseFloat(style[`border${side}Width`]) || 0,
          style: style[`border${side}Style`],
          color: rgba(style[`border${side}Color`]),
        })),
        boxShadow: shadows(style.boxShadow),
        opacity: Number(style.opacity),
      },
      textPath: text,
      ownText: text !== null && text.path.length === 0,
    };
  });
}

/**
 * An indented outline of every visible element (tag, id, classes, anatomy
 * hooks, role and label, box, own text): what a mapping file's author reads
 * to name selectors on either side.
 */
export function outlinePage() {
  const skip = new Set([
    "script", "style", "link", "meta", "template", "noscript", "path", "g", "defs", "use", "circle",
    "rect", "line", "polyline", "polygon", "ellipse", "symbol", "lineargradient", "radialgradient",
    "stop", "clippath", "mask", "filter", "fegaussianblur", "feturbulence", "fedisplacementmap",
  ]);
  const lines = [];
  const describe = (element, rect) => {
    const tag = element.tagName.toLowerCase();
    let text = tag;
    if (element.id) text += `#${element.id}`;
    const classes = typeof element.className === "string" ? element.className.trim().split(/\s+/).filter(Boolean) : [];
    if (classes.length > 0) text += `.${classes.slice(0, 5).join(".")}`;
    for (const name of ["data-scope", "data-part", "data-state", "data-frame", "data-space", "role", "aria-label"]) {
      const value = element.getAttribute(name);
      if (value !== null) text += `[${name}="${value.slice(0, 40)}"]`;
    }
    text += ` @${Math.round(rect.x)},${Math.round(rect.y)} ${Math.round(rect.width)}x${Math.round(rect.height)}`;
    const own = Array.from(element.childNodes)
      .filter((child) => child.nodeType === Node.TEXT_NODE)
      .map((child) => child.textContent.trim())
      .join(" ")
      .replace(/\s+/g, " ");
    if (own !== "") text += `  "${own.slice(0, 40)}"`;
    return text;
  };
  const walk = (element, depth) => {
    const tag = element.tagName.toLowerCase();
    if (skip.has(tag)) return;
    const style = getComputedStyle(element);
    if (style.display === "none") return;
    const rect = element.getBoundingClientRect();
    const visible =
      rect.width > 0 &&
      rect.height > 0 &&
      style.visibility !== "hidden" &&
      rect.right > 0 &&
      rect.bottom > 0 &&
      rect.left < window.innerWidth &&
      rect.top < window.innerHeight;
    if (visible) lines.push(`${"  ".repeat(depth)}${describe(element, rect)}`);
    if (tag === "svg" || depth > 40) return;
    for (const child of element.children) walk(child, depth + (visible ? 1 : 0));
  };
  walk(document.body, 0);
  return lines.join("\n");
}

/**
 * The pixel comparison, on a blank page: both PNGs (data URLs) decoded into
 * canvases, a YIQ colour distance per pixel (the perceptual metric
 * pixelmatch uses, written out here), mismatched where it exceeds
 * `threshold`, scored per tile. Returns the side-by-side sheet, the 50 %
 * onion skin, the heatmap over a dimmed mockup (worst tiles numbered), the
 * element-box sheet and the numbers.
 */
export async function compareImages({ mockup, app, scale, threshold, tileCss, labels, marks, worstCount }) {
  const load = (src) =>
    new Promise((resolve, reject) => {
      const image = new Image();
      image.onload = () => resolve(image);
      image.onerror = () => reject(new Error("could not decode a capture"));
      image.src = src;
    });
  const [mockupImage, appImage] = await Promise.all([load(mockup), load(app)]);
  const width = mockupImage.naturalWidth;
  const height = mockupImage.naturalHeight;
  const makeCanvas = (w, h) => {
    const canvas = document.createElement("canvas");
    canvas.width = w;
    canvas.height = h;
    return [canvas, canvas.getContext("2d", { willReadFrequently: true })];
  };
  const [, mockupContext] = makeCanvas(width, height);
  mockupContext.drawImage(mockupImage, 0, 0);
  const [, appContext] = makeCanvas(width, height);
  appContext.fillStyle = "#000";
  appContext.fillRect(0, 0, width, height);
  appContext.drawImage(appImage, 0, 0);
  const a = mockupContext.getImageData(0, 0, width, height).data;
  const b = appContext.getImageData(0, 0, width, height).data;

  const maxDelta = 35215;
  const limit = maxDelta * threshold * threshold;
  const tile = Math.round(tileCss * scale);
  const columns = Math.ceil(width / tile);
  const rows = Math.ceil(height / tile);
  const tiles = Array.from({ length: columns * rows }, (_, index) => ({
    column: index % columns,
    row: Math.floor(index / columns),
    pixels: 0,
    mismatched: 0,
    sum: 0,
  }));
  const [diffCanvas, diffContext] = makeCanvas(width, height);
  const heat = diffContext.createImageData(width, height);
  const out = heat.data;
  let mismatched = 0;
  for (let y = 0; y < height; y += 1) {
    const tileRow = Math.floor(y / tile) * columns;
    for (let x = 0; x < width; x += 1) {
      const i = (y * width + x) * 4;
      const r1 = a[i], g1 = a[i + 1], b1 = a[i + 2];
      const r2 = b[i], g2 = b[i + 1], b2 = b[i + 2];
      const dy = (r1 - r2) * 0.29889531 + (g1 - g2) * 0.58662247 + (b1 - b2) * 0.11448223;
      const di = (r1 - r2) * 0.59597799 - (g1 - g2) * 0.2741761 - (b1 - b2) * 0.32180189;
      const dq = (r1 - r2) * 0.21147017 - (g1 - g2) * 0.52261711 + (b1 - b2) * 0.31114694;
      const delta = 0.5053 * dy * dy + 0.299 * di * di + 0.1957 * dq * dq;
      const cell = tiles[tileRow + Math.floor(x / tile)];
      cell.pixels += 1;
      const normalized = Math.sqrt(delta / maxDelta);
      cell.sum += normalized;
      if (delta > limit) {
        mismatched += 1;
        cell.mismatched += 1;
        const strength = Math.min(1, (normalized - threshold) / (0.5 - threshold));
        out[i] = 255;
        out[i + 1] = Math.round(225 * (1 - strength));
        out[i + 2] = 0;
      } else {
        const gray = Math.round((r1 * 0.299 + g1 * 0.587 + b1 * 0.114) * 0.3);
        out[i] = gray;
        out[i + 1] = gray;
        out[i + 2] = gray;
      }
      out[i + 3] = 255;
    }
  }
  diffContext.putImageData(heat, 0, 0);
  const scored = tiles.map((cell) => ({
    column: cell.column,
    row: cell.row,
    x: (cell.column * tile) / scale,
    y: (cell.row * tile) / scale,
    size: tile / scale,
    mismatch: cell.pixels === 0 ? 0 : cell.mismatched / cell.pixels,
    meanDelta: cell.pixels === 0 ? 0 : cell.sum / cell.pixels,
  }));
  const worst = [...scored]
    .filter((cell) => cell.mismatch > 0)
    .sort((left, right) => right.mismatch - left.mismatch || right.meanDelta - left.meanDelta)
    .slice(0, worstCount);
  const font = Math.round(13 * scale);
  diffContext.lineWidth = Math.max(1, Math.round(scale * 1.5));
  diffContext.font = `700 ${font}px system-ui, sans-serif`;
  worst.forEach((cell, index) => {
    diffContext.strokeStyle = "#00e5ff";
    diffContext.strokeRect(cell.column * tile + 1, cell.row * tile + 1, tile - 2, tile - 2);
    diffContext.fillStyle = "#00e5ff";
    diffContext.fillText(String(index + 1), cell.column * tile + 4 * scale, cell.row * tile + 15 * scale);
  });

  const header = Math.round(30 * scale);
  const [sideCanvas, sideContext] = makeCanvas(width * 2 + Math.round(8 * scale), height + header);
  sideContext.fillStyle = "#111";
  sideContext.fillRect(0, 0, sideCanvas.width, sideCanvas.height);
  sideContext.fillStyle = "#eee";
  sideContext.font = `600 ${font}px system-ui, sans-serif`;
  sideContext.fillText(labels.mockup, 8 * scale, 20 * scale);
  sideContext.fillText(labels.app, width + 16 * scale, 20 * scale);
  sideContext.drawImage(mockupImage, 0, header);
  sideContext.drawImage(appImage, width + Math.round(8 * scale), header);

  const [overlayCanvas, overlayContext] = makeCanvas(width, height);
  overlayContext.drawImage(mockupImage, 0, 0);
  overlayContext.globalAlpha = 0.5;
  overlayContext.drawImage(appImage, 0, 0);

  const [boxesCanvas, boxesContext] = makeCanvas(width, height);
  boxesContext.drawImage(mockupImage, 0, 0);
  boxesContext.fillStyle = "rgba(0, 0, 0, 0.55)";
  boxesContext.fillRect(0, 0, width, height);
  boxesContext.lineWidth = Math.max(1, Math.round(scale * 1.5));
  boxesContext.font = `700 ${font}px system-ui, sans-serif`;
  for (const mark of marks) {
    for (const [box, color, dash] of [
      [mark.mockup, "#00e5ff", []],
      [mark.app, "#ff3df2", [6 * scale, 4 * scale]],
    ]) {
      if (box === null) continue;
      boxesContext.setLineDash(dash);
      boxesContext.strokeStyle = color;
      boxesContext.strokeRect(box.x * scale, box.y * scale, box.width * scale, box.height * scale);
      boxesContext.fillStyle = color;
      boxesContext.fillText(String(mark.index), box.x * scale + 3 * scale, box.y * scale + 14 * scale);
    }
  }

  return {
    width,
    height,
    mismatched,
    total: width * height,
    tiles: scored,
    worst,
    images: {
      side: sideCanvas.toDataURL("image/png"),
      overlay: overlayCanvas.toDataURL("image/png"),
      diff: diffCanvas.toDataURL("image/png"),
      boxes: boxesCanvas.toDataURL("image/png"),
    },
  };
}

/** Counts pixels that differ at all between two same-sized PNGs, and the largest channel difference (the determinism check). */
export async function countDifferentPixels({ first, second }) {
  const load = (src) =>
    new Promise((resolve, reject) => {
      const image = new Image();
      image.onload = () => resolve(image);
      image.onerror = () => reject(new Error("could not decode a capture"));
      image.src = src;
    });
  const images = await Promise.all([load(first), load(second)]);
  const data = images.map((image) => {
    const canvas = document.createElement("canvas");
    canvas.width = image.naturalWidth;
    canvas.height = image.naturalHeight;
    const context = canvas.getContext("2d", { willReadFrequently: true });
    context.drawImage(image, 0, 0);
    return context.getImageData(0, 0, canvas.width, canvas.height).data;
  });
  if (data[0].length !== data[1].length) return { different: -1, maxDelta: 255 };
  let different = 0;
  let maxDelta = 0;
  for (let index = 0; index < data[0].length; index += 4) {
    let delta = 0;
    for (let channel = 0; channel < 3; channel += 1) {
      delta = Math.max(delta, Math.abs(data[0][index + channel] - data[1][index + channel]));
    }
    if (delta > 0) different += 1;
    maxDelta = Math.max(maxDelta, delta);
  }
  return { different, maxDelta };
}
