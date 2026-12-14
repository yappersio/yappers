// Run from apps/desktop against npm run dev:preview -- --port 14938.
// node e2e/perf/animation-audit.mjs before [look,...] [scale,...] [cpu,...]
import { chromium } from "playwright-core";
import { mkdir, writeFile, access } from "node:fs/promises";
import { gzipSync } from "node:zlib";
import { previewIds } from "../preview/index.mjs";

const looks = ["night-dark", "horizon-dark", "pixel-dark", "relay-dark", "sky-light",
  "lens-dark", "pixel-light", "sky-dark", "lens-light", "terminal-dark"];
const [label, selected = looks.join(","), scales = "1,2", rates = "1,4"] = process.argv.slice(2);
if (!/^[\w-]+$/.test(label ?? "")) throw Error("Specify a run label");
if (selected.split(",").some(look => !looks.includes(look))) throw Error("Unknown look");
const out = "../../target/perf/" + label;
await mkdir(out, { recursive: true });
const route = name => "/spaces/" + previewIds.space("tokyo") + "/channels/" + previewIds.channel("tokyo", name);
const general = route("general");
const shell = '[data-scope="shell"][data-part="root"]';
const viewport = { width: 1440, height: 900 };

function instrument() {
  performance.setResourceTimingBufferSize(20000);
  const count = (kind, amount = 1) => {
    const frame = window.recording?.frames.at(-1);
    if (frame) frame[kind] = (frame[kind] || 0) + amount;
  };
  for (const kind of ["ResizeObserver", "IntersectionObserver"]) {
    window[kind] = class extends window[kind] {
      constructor(callback, options) {
        super((entries, obs) => {
          count(kind);
          count(kind + "Entries", entries.length);
          callback(entries, obs);
        }, options);
      }
    };
  }
  document.fonts.addEventListener("loadingdone", () => count("fontLoads"));
  window.addEventListener("error", e => { if (/ResizeObserver/.test(e.message)) count("loops"); });
  // As in batch12-perf.mjs, count committed composite fibers which
  // mounted or performed work. Skip subtrees whose children were reused.
  function visit(node) {
    for (; node; node = node.sibling) {
      if ([0, 1, 11, 14, 15].includes(node.tag) && (!node.alternate || node.flags & 1)) {
        count("renders");
        const type = node.type;
        const name = type?.displayName || type?.name || type?.render?.name || type?.type?.name || "?";
        const totals = window.recording.components;
        totals[name] = (totals[name] || 0) + 1;
      }
      if (node.child && node.child !== node.alternate?.child) visit(node.child);
    }
  }
  window.__REACT_DEVTOOLS_GLOBAL_HOOK__ = {
    supportsFiber: true, renderers: new Map(),
    inject(renderer) { this.renderers.set(1, renderer); return 1; },
    onScheduleFiberRoot() {}, onCommitFiberUnmount() {}, onPostCommitFiberRoot() {}, checkDCE() {},
    onCommitFiberRoot(id, root) {
      if (window.recording) { count("commits"); visit(root.current.child); }
    },
  };
  const animate = Element.prototype.animate;
  Element.prototype.animate = function (frames, options) {
    window.recording?.animations.push([this.dataset.scope, this.dataset.part, frames, options]);
    return animate.call(this, frames, options);
  };
  for (const type of ["transitionstart", "animationstart"]) {
    document.addEventListener(type, event => {
      window.recording?.css.push([event.target.dataset.scope, event.target.dataset.part,
        event.propertyName || event.animationName]);
    }, true);
  }
}

async function measure({ name, action, expected, duration }) {
  const raf = () => new Promise(requestAnimationFrame);
  const preview = window.__HUB_PREVIEW__;
  const find = selector => document.querySelector(selector);
  const start = await raf();
  const result = window.recording = { name, frames: [{ t: start }], animations: [], css: [], components: {} };
  performance.mark("audit:" + name);
  let pending = false;
  if (action.look) {
    pending = true;
    preview.setLook(action.look).then(() => { pending = false; });
  } else if (action.toast) {
    window.ids = [1, 2, 3].map(i => window.toast.show({ tone: "info", title: "Saved " + i, duration: "persistent" }));
  } else if (action.dismiss) {
    window.ids.forEach(id => window.toast.dismiss(id));
  } else {
    const target = find(action);
    if (!target) throw Error("Missing trigger " + action);
    target.dispatchEvent(new PointerEvent("pointerdown", { bubbles: true, button: 0 }));
    target.click();
  }
  // Include the input stall and at least five intervals, even when
  // throttling exhausts the nominal animation duration on the first one.
  let last = start;
  do {
    const t = await raf();
    result.frames.at(-1).ms = +(t - last).toFixed(2);
    result.frames.push({ t });
    last = t;
    if (last - start > 120000 && (!find(expected) || pending)) throw Error("Timeout " + name + " " + expected + " " + preview.currentRoute());
  } while (last - start < duration || result.frames.length < 6 || pending || !find(expected));
  performance.mark("end:" + name);
  window.recording = null;
  result.resources = performance.getEntriesByType("resource").filter(e => e.startTime >= start)
    .map(e => [e.initiatorType, e.name.slice(0, 180), Math.round(e.duration)]);
  return result;
}
const browser = await chromium.launch({ headless: true });
try {
  const page = await browser.newPage({ viewport });
  page.setDefaultTimeout(30000);
  await page.addInitScript(instrument);
  await page.routeWebSocket(/.*/, () => {});
  page.on("pageerror", error => console.warn(error.message));
  const cdp = await page.context().newCDPSession(page);
  let layers, changes = [];
  cdp.on("LayerTree.layerTreeDidChange", ({ layers: tree }) => {
    const next = new Set(tree?.map(layer => layer.layerId));
    if (layers) changes.push([next.difference(layers).size, layers.difference(next).size, next.size]);
    layers = next;
  });
  await cdp.send("LayerTree.enable");
  const trace = [];
  cdp.on("Tracing.dataCollected", ({ value }) => trace.push(...value));
  const resize = async (width, deviceScaleFactor) => {
    await cdp.send("Emulation.setDeviceMetricsOverride", { width, height: 900, deviceScaleFactor, mobile: false });
    await page.waitForTimeout(350);
  };
  const navigate = async path => {
    await page.evaluate(path => window.__HUB_PREVIEW__.navigate(path), path);
    await page.waitForTimeout(550);
  };
  const tool = name => '[data-scope="channel-header"][data-tool="' + name + '"] button';
  const members = tool("members");
  const dialog = '[data-scope=dialog][data-part=content]';
  const call = ".call-strip-summary";
  const no = selector => "body:not(:has(" + selector + "))";
  const query = new URLSearchParams({ scenario: "voice-connected", route: general,
    locale: "en", quality: "full", lock: "set", run: "none" });
  async function load(look) {
    query.set("look", look);
    await page.goto("http://127.0.0.1:" + (process.env.PORT || 14938) + "/?" + query, {timeout: 120000});
    await page.waitForSelector(members, {timeout: 40000});
    await page.evaluate(async () => {
      await window.__HUB_PREVIEW__.ready;
      window.toast = (await import(performance.getEntriesByType("resource")
        .find(entry => entry.name.includes("/shared/ui/overlay/toast.ts")).name)).toast;
    });
  }
  for (const cpu of rates.split(",").map(Number)) for (const scale of scales.split(",").map(Number)) {
    await resize(1440, scale);
    for (const look of selected.split(",")) {
      const path = out + "/" + look + "-" + scale + "dpr-" + cpu + "cpu";
      if (await access(path + ".json").then(() => true, () => false)) continue;
      console.log(path);
      await load(look);
      await page.waitForSelector("html.hub-look-" + look);
      await page.waitForSelector(members);
      await page.waitForTimeout(550);
      const results = [];
      async function run(name, action, expected, duration = 400) {
        changes = [];
        const result = await page.evaluate(measure, { name, action, expected, duration });
        result.layers = changes;
        results.push(result);
        const ms = result.frames.map(f => f.ms || 0);
        console.log(name, ms.length - 1, Math.max(...ms), ms.filter(t => t > 33).length,
          result.animations.length, result.css.length);
      }
      const throttle = rate => cdp.send("Emulation.setCPUThrottlingRate", { rate });
      await throttle(cpu);
      await cdp.send("Tracing.start", { categories: "devtools.timeline,blink.user_timing,blink.animations,disabled-by-default-devtools.timeline,disabled-by-default-devtools.timeline.frame", transferMode: "ReportEvents" });
      try {
        await run("members-close", members, shell + '[data-context=released]:not([data-context-motion])');
        await run("members-open", members, shell + '[data-context=docked]:not([data-context-motion])');
        await run("morph-pins", tool("pins"), '[data-part=context-content]');
        await run("morph-members", members, '[data-part=context-content]');
        for (const [name, selector] of [["dialog", 'button[aria-label="Invite people"]'],
          ["image", 'button[aria-label^="Preview shibuya"]']]) {
          await run(name + "-open", selector, name === "image" ? "[data-viewer]" : dialog, 500);
          await run(name + "-close", '[data-scope=dialog][data-part=close]', no(dialog));
        }
        const deck = '[data-scope=toast][data-part=root]';
        await run("toast-open", { toast: true }, deck);
        await run("toast-close", { dismiss: true }, no(deck));
        await throttle(1);
        await resize(920, scale);
        const sheet = '[data-scope=sheet][data-presentation=overlay]';
        if (await page.locator(sheet).count()) {
          await page.locator(sheet + " [data-part=close]").first().evaluate(x => x.click());
          await page.waitForSelector(sheet, {state:"detached"});
        }
        await throttle(cpu);
        await run("sheet-open", members, sheet);
        await run("sheet-close", sheet + ' [data-part=close]', no(sheet));
        await throttle(1);
        await resize(1440, scale);
        if (!await page.locator(shell + "[data-context=docked]").count()) {
          await page.locator(members).first().evaluate(x => x.click());
          await page.waitForTimeout(400);
        }
        await navigate(route("lounge"));
        await page.waitForSelector(call);
        if (await page.locator(call + '[aria-expanded=false]').count()) {
          await page.locator(call).first().evaluate(x => x.click());
          await page.waitForTimeout(400);
        }
        await throttle(cpu);
        for (const expanded of [false, true]) {
          await run(expanded ? "call-open" : "call-close", call, '[data-call-expansion][data-expanded="' + expanded + '"]');
        }
        await throttle(1);
        await navigate(general);
        const space = await page.evaluate(() => document.querySelectorAll('[data-switcher-item^="space:"]')[1].dataset.switcherItem);
        await throttle(cpu);
        await run("space", '[data-switcher-item="' + space + '"]', 'body', 950);
        await throttle(1);
        await page.waitForFunction(id => window.__HUB_PREVIEW__.currentRoute().includes(id), space.slice(6));
        await page.waitForTimeout(1000);
        await navigate(general);
        await page.waitForSelector(members + ":visible");
        await throttle(cpu);
        const next = looks[(looks.indexOf(look) + 1) % looks.length];
        await run("look", { look: next }, "html.hub-look-" + next + " " + members, 800);
      } finally {
        await throttle(1);
        const finished = new Promise(resolve => cdp.once("Tracing.tracingComplete", resolve));
        await cdp.send("Tracing.end");
        if ((await finished).dataLossOccurred) throw Error("Incomplete trace");
        const file = path + (results.length === 16 ? "" : ".incomplete");
        await writeFile(file + ".trace.json.gz", gzipSync(JSON.stringify({ traceEvents: trace }), { level: 1 }));
        trace.length = 0;
        await writeFile(file + ".json", JSON.stringify({ look, scale, cpu, version: browser.version(), results }));
      }
    }
  }
} finally {
  await browser.close();
}
