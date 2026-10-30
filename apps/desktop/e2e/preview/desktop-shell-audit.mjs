// Run from apps/desktop against an already running local mocked preview.
// node e2e/preview/desktop-shell-audit.mjs [output-name] [all|look-list] [port]
import { chromium } from "playwright-core";
import { mkdir, readFile, writeFile } from "node:fs/promises";
import { collectHeaderIntegrity } from "./header-integrity-audit.mjs";
import { collectHeaderContent } from "./header-content-audit.mjs";
import { relayCutContract } from "./relay-cut-contract.mjs";
import { collectHeaderGaps } from "./header-gap-audit.mjs";
import { collectHeaderBadges } from "./header-badge-audit.mjs";
import { collectHeaderLogo } from "./header-logo-audit.mjs";

if (process.argv.includes("--help")) {
  console.log("Usage: node e2e/preview/desktop-shell-audit.mjs [output-name] [all|look-list] [port=1430] [scenario-list] [width-list]");
  process.exit(0);
}
const port = Number(process.argv[4] ?? 1430);
if (!Number.isInteger(port) || port < 1 || port > 65535) throw new Error("Invalid local preview port");
const previewUrl = `http://127.0.0.1:${port}/`;
const root = `e2e/preview/out/${process.argv[2] ?? "desktop-shell-audit"}`;
const supportedLooks = ["sky-light", "sky-dark", "night-dark", "lens-light", "lens-dark", "horizon-dark", "pixel-light", "pixel-dark", "relay-dark", "terminal-dark"];
const looks = process.argv[3] && process.argv[3] !== "all" ? process.argv[3].split(",") : supportedLooks;
for (const look of looks) if (!supportedLooks.includes(look)) throw new Error(`Unknown look: ${look}`);
const configuration = JSON.parse(await readFile("src-tauri/tauri.conf.json", "utf8"));
const { minWidth: minimumWidth, minHeight: minimumHeight } = configuration.app.windows.find(window => window.label === "main");
const maximumWidth = 1920;
// The busy world at every width step, and the empty world (no Spaces: the dock's actions).
const scenarios = (process.argv[5] ?? "workspaces-three,empty").split(",");
const widthStep = 50;
const widths = process.argv[6] ? process.argv[6].split(",").map(Number) : [...new Set([
  ...Array.from({ length: Math.floor((maximumWidth - minimumWidth) / widthStep) + 1 }, (_, i) => minimumWidth + i * widthStep),
  900, 960, 1024, 1100, 1280, 1366, 1440, maximumWidth,
])].sort((a, b) => a - b);
await mkdir(root, { recursive: true });
if (looks.includes("relay-dark")) {
  const contract=await relayCutContract();
  await writeFile(`${root}/relay-source-contract.json`,JSON.stringify(contract,null,2));
  if (contract.issues.length) throw new Error("Relay cut geometry bypasses the shared primitive");
}
await writeFile(`${root}/configuration.json`, JSON.stringify({ minimumWidth, minimumHeight, maximumWidth, widthStep, widths, looks, scenarios }, null, 2));

/** Ambient artwork can continue; moving control boxes must settle after resize. */
async function waitForHeaderLayout(page) {
  // Logo centring is measured at rest, after its intentional notification hop.
  await page.waitForFunction(
    () => !document.querySelector('header [data-scope="brand-bird"][data-notifying]'),
    undefined, { timeout: 10_000 });
  // Running finite header transitions (the arc re-standing after a resize) end before anything
  // is read; one still running after 2 s is reported rather than waited on forever.
  const stuck = await page.evaluate(() => {
    const running = (document.querySelector('header[data-region="banner"]')
      ?.getAnimations({ subtree: true }) ?? []).filter(animation =>
      animation.playState === "running" &&
      Number.isFinite(animation.effect?.getComputedTiming().endTime));
    return Promise.race([
      Promise.all(running.map(animation => animation.finished.catch(() => {}))).then(() => false),
      new Promise(resolve => setTimeout(() => resolve(true), 2000)),
    ]);
  });
  await page.evaluate(() => new Promise(resolve => {
    let previous = "", stable = 0, frames = 0;
    const tick = () => {
      const state = [...document.querySelectorAll('header[data-region="banner"] button,[data-region="switcher"] button,[data-region="switcher"] [data-scope="horizon-beacon"][data-part="label"]')]
        .filter(node => !node.closest("[inert],[data-far]") && node.checkVisibility({ opacityProperty: true, visibilityProperty: true }))
        .map(node => {
          const box = node.getBoundingClientRect();
          return [box.x, box.y, box.width, box.height].map(value => value.toFixed(1)).join(",");
        }).join("|");
      stable = state === previous ? stable + 1 : 0;
      previous = state;
      if (stable >= 4 || ++frames > 100) resolve();
      else requestAnimationFrame(tick);
    };
    requestAnimationFrame(tick);
  }));
  return stuck;
}

/** This function runs in the page; its helpers deliberately have no Node closure. */
function collectHeaderLayout() {
  const header = document.querySelector('header[data-region="banner"]');
  const switcher = document.querySelector('[data-region="switcher"]');
  if (!header) throw new Error("Preview has no desktop header");
  const all = [...document.querySelectorAll(
    'header[data-region="banner"] button,header[data-region="banner"] a[href],header[data-region="banner"] [data-scope="voice-chip"][data-part="root"],header[data-region="banner"] [data-scope="dm-call-chip"][data-part="root"]',
  ), ...(switcher ? [...switcher.querySelectorAll("button,a[href]")]
    .filter(node => node.getBoundingClientRect().top < header.getBoundingClientRect().bottom) : [])];
  const nodes = [...new Set(all)].filter(node => !node.closest("[inert],[data-far]") &&
    node.checkVisibility({ opacityProperty: true, visibilityProperty: true }) && node.getBoundingClientRect().width > 2);
  const boxes = nodes.map(node => {
    const box = node.getBoundingClientRect();
    let left = box.left, right = box.right, top = box.top, bottom = box.bottom;
    for (let parent = node.parentElement; parent; parent = parent.parentElement) {
      const css = getComputedStyle(parent), bounds = parent.getBoundingClientRect();
      if (["hidden", "clip", "auto", "scroll"].includes(css.overflowX)) {
        left = Math.max(left, bounds.left); right = Math.min(right, bounds.right);
      }
      if (["hidden", "clip", "auto", "scroll"].includes(css.overflowY)) {
        top = Math.max(top, bounds.top); bottom = Math.min(bottom, bounds.bottom);
      }
    }
    return { node, name: node.getAttribute("aria-label") || node.textContent.trim(),
      left, right, top, bottom, rawLeft: box.left, rawRight: box.right };
  });
  const issues = [];
  for (let i = 0; i < boxes.length; i++) {
    const a = boxes[i];
    if (!a.node.closest("[data-scroller]") && (a.rawLeft < -.5 || a.rawRight > innerWidth + .5
      || a.top < -.5 || a.bottom > innerHeight + .5)) {
      issues.push({ kind: "outside", control: a.name });
    }
    for (let j = i + 1; j < boxes.length; j++) {
      const b = boxes[j];
      if (a.node.contains(b.node) || b.node.contains(a.node)) continue;
      const dx = Math.min(a.right, b.right) - Math.max(a.left, b.left);
      const dy = Math.min(a.bottom, b.bottom) - Math.max(a.top, b.top);
      if (dx > 1 && dy > 1) issues.push({ kind: "overlap", a: a.name, b: b.name, dx, dy });
    }
  }
  const labels = [...(switcher?.querySelectorAll('[data-part="label"], [data-part="name"]') ?? [])]
    .filter(node => !node.closest('[inert],[data-far],[data-orientation="vertical"]') && node.checkVisibility({ opacityProperty: true, visibilityProperty: true }));
  for (const label of labels) {
    const box = label.getBoundingClientRect();
    const scroller = label.closest("[data-scroller]")?.getBoundingClientRect();
    const cutsItself = label.clientWidth > 1 && getComputedStyle(label).overflowX !== "visible" && label.scrollWidth > label.clientWidth + 1;
    const cutsAtEdge = scroller && box.right > scroller.left && box.left < scroller.right &&
      (box.left < scroller.left - 1 || box.right > scroller.right + 1);
    const density = switcher?.dataset.density;
    const shortening = density === "short" && getComputedStyle(label).textOverflow === "ellipsis";
    const iconScroll = density === "icons";
    if ((!shortening && cutsItself) || (!iconScroll && cutsAtEdge))
      issues.push({ kind: "cut-label", text: label.textContent.trim() });
  }
  const shell = document.querySelector('[data-scope="shell"][data-part="root"]');
  const logicalWidth = shell.clientWidth;
  if (logicalWidth >= 900 && switcher?.dataset.presentation === "menu") issues.push({ kind: "dock-replaced" });
  const brand = header.querySelector('[data-scope="shell"][data-part="brand"]');
  const search = header.querySelector('[data-scope="search-pill"][data-part="root"]');
  if (brand && search && logicalWidth >= 900 && !document.documentElement.classList.contains("hub-exp-pixel")) {
    const a = brand.getBoundingClientRect(), b = search.getBoundingClientRect();
    if (Math.abs((a.top+a.bottom)/2-(b.top+b.bottom)/2) > 8)
      issues.push({ kind: "header-tools-wrapped", brandTop: a.top, searchTop: b.top });
  }
  const actions = [...(switcher?.querySelectorAll('[data-switcher-item="create"],[data-switcher-item="join"]') ?? [])];
  if (logicalWidth >= 900 && actions.length !== 2) issues.push({ kind: "missing-dock-actions" });
  if (logicalWidth >= 900 && switcher && !switcher.hasAttribute("data-has-spaces")
    && actions.some(e => parseFloat(getComputedStyle(e).opacity)<.99)) issues.push({ kind: "hidden-empty-action" });
  if (switcher?.querySelector('[data-switcher-item][title]')) issues.push({ kind: "native-title" });
  for (const action of actions) if (action.tabIndex !== 0 || !action.getAttribute("aria-label")
    || action.closest('[inert],[aria-hidden="true"]')) issues.push({ kind: "inaccessible-dock-action" });
  if (document.documentElement.classList.contains("hub-exp-relay")) {
    for (const element of document.querySelectorAll('body *')) {
      if (!element.checkVisibility({ visibilityProperty: true }) || element.getBoundingClientRect().width < 2) continue;
      const css = getComputedStyle(element);
      const before = getComputedStyle(element,"::before"), after = getComputedStyle(element,"::after");
      const shapes = [css, before, after].filter(p => p.clipPath.startsWith("polygon("));
      if (!shapes.length) continue;
      if (shapes.some(p => p.getPropertyValue("--hub-cut-primitive").trim() !== "1"))
        issues.push({ kind: "unowned-relay-cut", surface: element.className });
      const edge = parseFloat(css.borderTopWidth)>0 && !["transparent","rgba(0, 0, 0, 0)"].includes(css.borderTopColor);
      const configured = shapes.some(p => {
        const width = p.getPropertyValue("--_line-w").trim();
        const colour = p.getPropertyValue("--_line").trim();
        return width ? parseFloat(width)>0 && colour && colour!=="transparent"
          : !!p.getPropertyValue("--_edge").trim();
      });
      // The inner editor shares its composer's complete frame and has no independent edge.
      const editor = element.matches('.hub-scope-text-area.hub-part-control')
        && element.closest('.hub-scope-composer');
      if (element.matches('.workspace-material.is-focused') && !matchMedia('(forced-colors: active)').matches) {
        const keyboard = element.matches(':has(+ .workspace-window :focus-visible:not(input,textarea,[contenteditable="true"]))');
        const probe = document.createElement('span');
        probe.style.backgroundColor = keyboard ? css.getPropertyValue('--hub-focus-ring')
          : `color-mix(in srgb,${css.getPropertyValue('--hub-focus-ring')} 70%,${css.getPropertyValue('--hub-line-default')})`;
        element.append(probe);
        const expected = getComputedStyle(probe).backgroundColor;
        probe.remove();
        if (after.backgroundColor !== expected)
          issues.push({ kind: 'cut-focus-colour', actual: after.backgroundColor, expected });
      }
      if (!editor && (edge || configured) && ![before,after].some(p => p.content !== "none" && p.clipPath.includes("evenodd")
        && !["transparent","rgba(0, 0, 0, 0)"].includes(p.backgroundColor)))
        issues.push({ kind: "missing-cut-edge", surface: element.className });
    }
  }
  const stage = document.querySelector('[data-scope="shell"][data-part="stage"]');
  if (document.documentElement.classList.contains("hub-exp-horizon")) {
    const scale = shell.getBoundingClientRect().width / logicalWidth;
    // What reaches below the bar: the orbit's labels, or the empty dock's actions (their framed
    // boxes, not the names inside) in their lane below 900 px. With none, the empty dock sits
    // in the bar's row and the panels keep the gutter from the bar itself.
    const barBottom = header.getBoundingClientRect().bottom;
    const labels = [...switcher.querySelectorAll(
      '[data-scope="horizon-beacon"][data-part="label"],[data-dock-action-name]')]
      .map(e => e.closest("[data-switcher-item]") ?? e)
      .filter(e => e.checkVisibility({ opacityProperty: true }) &&
        parseFloat(getComputedStyle(e).opacity) > .05 &&
        e.getBoundingClientRect().bottom > barBottom);
    const bottom = labels.length ? Math.max(...labels.map(e => e.getBoundingClientRect().bottom))
      : barBottom;
    const gap = stage.getBoundingClientRect().top - bottom;
    const wanted = parseFloat(getComputedStyle(stage).getPropertyValue("--hub-shell-gutter")) * scale;
    if (Number.isFinite(bottom) && Math.abs(gap-wanted)>2)
      issues.push({ kind: "orbit-panel-gap", gap, wanted });
    // The curve has no 56 px lane: below 900 px the beacons stand in their own row.
    const planets = '[data-part="list"] > [data-arc]:not([data-far]) [data-switcher-item]';
    if (logicalWidth >= 900) for (const planet of switcher.querySelectorAll(planets)) {
      const r = planet.getBoundingClientRect(), x=(r.left+r.right)/2/scale;
      const curve=3250-Math.sqrt(3200**2-(x-logicalWidth/2)**2);
      if (Math.abs((r.top+r.bottom)/2/scale-curve)>2)
        issues.push({ kind: "orbit-detached", control: planet.getAttribute("aria-label") });
    }
  }
  return {
    issues,
    voicePill: !!header.querySelector('[data-scope="voice-chip"]'),
    presentation: switcher?.getAttribute("data-presentation"),
    headerBottom: header.getBoundingClientRect().bottom,
    stageTop: stage.getBoundingClientRect().top,
    gutter: getComputedStyle(stage).getPropertyValue("--hub-shell-gutter").trim(),
  };
}

const results = [], jobs = [...looks];
// Relay also runs with its tab labels off (Settings > Appearance), the icon-only row.
const variants = look => look === "relay-dark" ? [{}, { relayLabels: "off" }] : [{}];
async function worker() {
  const browser = await chromium.launch({ executablePath: "C:/Program Files (x86)/Microsoft/Edge/Application/msedge.exe", headless: true });
  try {
    for (;;) {
      const look = jobs.shift();
      if (!look) break;
      for (const scenario of scenarios) for (const variant of variants(look))
      for (const locale of ["en", "tr"]) for (const zoom of [1, 1.5]) {
        const context = await browser.newContext({ viewport: { width: minimumWidth, height: 900 } });
        // The audit never contacts a remote source or starts a preview service.
        await context.route("**/*", route => route.request().url().startsWith(previewUrl) ? route.continue() : route.abort());
        try {
          const page = await context.newPage();
          const params = { scenario, route: "/workspaces", look, locale, chatMode: "spaces",
            ...variant };
          await page.goto(previewUrl + "?" + new URLSearchParams(params));
          await page.waitForFunction(() => window.__HUB_PREVIEW__?.ready);
          await page.evaluate(() => window.__HUB_PREVIEW__.ready);
          await page.evaluate(value => { document.documentElement.style.zoom = String(value); }, zoom);
          await page.waitForTimeout(700);
          await page.evaluate(() => document.fonts.ready);
          const scenarioWidths = process.argv[6] || scenario === "workspaces-three" ? widths
            : [900,960,1024,1280,1366,1440,1920];
          for (const height of [900, minimumHeight]) for (const width of scenarioWidths) {
            await page.setViewportSize({ width, height });
            await page.waitForTimeout(180);
            const stuck = await waitForHeaderLayout(page);
            if (scenario === "desktop-dock-hover") {
              const create=page.locator('[data-switcher-item="create"]');
              if (await create.count()) { await create.hover(); await page.waitForTimeout(200); }
            }
            const layout = await page.evaluate(collectHeaderLayout);
            const gaps = await page.evaluate(collectHeaderGaps);
            const badges = await page.evaluate(collectHeaderBadges);
            const logo = await page.evaluate(collectHeaderLogo);
            const content = await page.evaluate(collectHeaderContent);
            const integrity = await page.evaluate(collectHeaderIntegrity);
            results.push({ look, ...variant, locale, scenario, zoom, width, height, ...layout,
              gaps: gaps.gaps, badges: badges.badges, logo: logo.marks,
              issues: [...stuck ? [{ kind: "header-animation-stuck" }] : [], ...layout.issues,
                ...gaps.issues, ...badges.issues, ...logo.issues,
                ...content.issues, ...integrity.issues] });
          }
        } finally { await context.close(); }
      }
      console.log("measured", look);
      await writeFile(`${root}/results.json`, JSON.stringify(results, null, 2));
    }
  } finally { await browser.close(); }
}
const workers = await Promise.allSettled(Array.from({ length: Math.min(3, looks.length) }, worker));
await writeFile(`${root}/results.json`, JSON.stringify(results, null, 2));
const summary = looks.map(look => {
  const cases = results.filter(result => result.look === look);
  return {
    look, cases: cases.length,
    issueCases: cases.filter(result => result.issues.length).length,
    overlapCases: cases.filter(result => result.issues.some(issue => issue.kind === "overlap")).length,
    outsideCases: cases.filter(result => result.issues.some(issue => issue.kind === "outside")).length,
    cutLabelCases: cases.filter(result => result.issues.some(issue => issue.kind === "cut-label")).length,
    gapCases: cases.filter(result => result.issues.some(issue => issue.kind === "header-gap")).length,
    badgeCases: cases.filter(result => result.issues.some(issue => issue.kind.startsWith("badge-"))).length,
    logoCases: cases.filter(result => result.issues.some(issue => issue.kind.startsWith("logo-"))).length,
    maximumGap: Math.max(0, ...cases.flatMap(result => result.gaps.map(gap => gap.gap))),
    voicePillCases: cases.filter(result => result.voicePill).length,
  };
});
await writeFile(`${root}/summary.json`, JSON.stringify(summary, null, 2));
console.log(JSON.stringify(summary));
const failures = workers.filter(result => result.status === "rejected");
for (const failure of failures) console.error(failure.reason);
const runs = looks.reduce((total, look) => total + variants(look).length, 0);
if (failures.length || results.some(result => result.issues.length) || results.length !== runs * scenarios.reduce((total, scenario) =>
  total + (process.argv[6] || scenario === "workspaces-three" ? widths.length : 7),0) * 8) process.exitCode = 1;
