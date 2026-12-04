// Rendered contrast audit (typography and contrast pass, 2026-12-04). The token test
// (src/shared/theme/tokenContrast.test.ts) proves the look's pairs; this proves what a skin
// actually paints: for every visible text run and icon in a scenario, the computed ink against
// the composited background behind it, in every requested look. A run on art (a background image
// or gradient anywhere under it) is listed as "on art" and not judged, since its backdrop is not
// one colour. Reuses a preview server already listening on the port.
//
//   node e2e/preview/contrast-audit.mjs --port 1463 --scenario a,b --look all [--locale tr]
//     [--out typography/contrast] [--hover]
//
// `--hover` also hovers and focuses each row-like control (links, buttons, menu items, options)
// once and judges it in that state. Writes <out>/contrast-report.json and contrast-report.txt;
// exits 1 when any run is under its floor (4.5:1 text, 3:1 large text and icons).

import { mkdir, writeFile } from "node:fs/promises";
import path from "node:path";
import { fileURLToPath } from "node:url";

import { chromium } from "playwright-core";


const LOOK_IDS = ["sky-light", "sky-dark", "night-dark", "lens-light", "lens-dark", "horizon-dark",
  "pixel-light", "pixel-dark", "relay-dark", "terminal-dark"];
const here = path.dirname(fileURLToPath(import.meta.url));
const args = Object.fromEntries(
  process.argv.slice(2).reduce((pairs, arg, index, all) => {
    if (arg.startsWith("--")) pairs.push([arg.slice(2), all[index + 1]?.startsWith("--") ? "1" : all[index + 1] ?? "1"]);
    return pairs;
  }, []),
);
const port = args.port ?? "1463";
const scenarios = (args.scenario ?? "spaces-text-members").split(",");
const looks = !args.look || args.look === "all" ? LOOK_IDS : args.look.split(",");
const locale = args.locale ?? "tr";
const outDir = path.join(here, "out", args.out ?? "contrast");
const hover = args.hover !== undefined;

/** Runs in the page: every visible text run and icon with its ink, backdrop and floor. */
function auditPage(state) {
  const parse = (value) => {
    const match = value.match(/rgba?\(([^)]+)\)/);
    if (!match) return null;
    const parts = match[1].split(/[\s,/]+/).filter(Boolean).map(Number);
    return { r: parts[0], g: parts[1], b: parts[2], a: parts.length > 3 ? parts[3] : 1 };
  };
  const over = (top, bottom) => {
    const a = top.a + bottom.a * (1 - top.a);
    if (a === 0) return { r: 0, g: 0, b: 0, a: 0 };
    const mix = (key) => (top[key] * top.a + bottom[key] * bottom.a * (1 - top.a)) / a;
    return { r: mix("r"), g: mix("g"), b: mix("b"), a };
  };
  const luminance = ({ r, g, b }) => {
    const channel = (value) => {
      const c = value / 255;
      return c <= 0.03928 ? c / 12.92 : ((c + 0.055) / 1.055) ** 2.4;
    };
    return 0.2126 * channel(r) + 0.7152 * channel(g) + 0.0722 * channel(b);
  };
  const ratio = (a, b) => {
    const [hi, lo] = [luminance(a), luminance(b)].sort((x, y) => y - x);
    return (hi + 0.05) / (lo + 0.05);
  };
  /**
   * The colour behind `element`: every box under its centre (document.elementsFromPoint, so a
   * sibling's fill or a cover picture counts, not only ancestors), composited top-down until an
   * opaque one, with a host's ::before/::after when it covers the host. Null on art: a picture,
   * canvas, video or background image under the run.
   */
  const backdrop = (element) => {
    const rect = element.getBoundingClientRect();
    const x = Math.min(innerWidth - 1, Math.max(0, rect.left + Math.min(rect.width / 2, 12)));
    const y = Math.min(innerHeight - 1, Math.max(0, rect.top + rect.height / 2));
    const stack = document.elementsFromPoint(x, y);
    const start = stack.findIndex((node) => node === element || element.contains(node));
    const layers = [];
    const isArtImage = (value) => value !== "none" && !/^url\("data:image\/svg/.test(value);
    for (const node of stack.slice(Math.max(0, start))) {
      if (node !== element && !node.contains(element) && /^(IMG|CANVAS|VIDEO|PICTURE)$/.test(node.tagName)) return null;
      if (node instanceof SVGElement && node !== element && !node.contains(element) && node.tagName.toLowerCase() === "svg") {
        const box = node.getBoundingClientRect();
        if (box.width > rect.width * 2 && box.height > rect.height * 2) return null;
        continue;
      }
      if (node instanceof SVGElement) continue;
      const style = getComputedStyle(node);
      if (isArtImage(style.backgroundImage)) return null;
      const box = node.getBoundingClientRect();
      for (const pseudo of ["::after", "::before"]) {
        const p = getComputedStyle(node, pseudo);
        if (p.content === "none" || p.content === "normal") continue;
        if (p.position !== "absolute" && p.position !== "fixed") continue;
        const covers = parseFloat(p.width) >= box.width - 2 && parseFloat(p.height) >= box.height - 2;
        if (!covers) continue;
        if (isArtImage(p.backgroundImage)) return null;
        const fill = parse(p.backgroundColor);
        if (fill && fill.a > 0) layers.push({ ...fill, a: fill.a * Number(p.opacity) });
      }
      const fill = parse(style.backgroundColor);
      if (fill && fill.a > 0) layers.push({ ...fill, a: fill.a * Number(style.opacity) });
      if (layers.length && layers[layers.length - 1].a >= 1) break;
    }
    // No opaque box under the run: glass over a world the hit test cannot see (an art canvas
    // takes no pointer events), so the backdrop is not one known colour.
    if (!layers.length || layers[layers.length - 1].a < 1) return null;
    return layers.reduceRight((below, top) => over(top, below), { r: 255, g: 255, b: 255, a: 1 });
  };
  const visible = (element) => {
    const rect = element.getBoundingClientRect();
    if (rect.width < 1 || rect.height < 1 || rect.bottom < 0 || rect.top > innerHeight || rect.right < 0 || rect.left > innerWidth) return false;
    for (let node = element; node; node = node.parentElement) {
      const style = getComputedStyle(node);
      if (style.visibility === "hidden" || style.display === "none" || Number(style.opacity) < 0.05) return false;
    }
    const x = Math.min(innerWidth - 1, Math.max(0, rect.left + rect.width / 2));
    const y = Math.min(innerHeight - 1, Math.max(0, rect.top + rect.height / 2));
    const hit = document.elementFromPoint(x, y);
    return hit !== null && (element.contains(hit) || hit.contains(element));
  };
  const effectiveOpacity = (element) => {
    let opacity = 1;
    for (let node = element; node; node = node.parentElement) opacity *= Number(getComputedStyle(node).opacity);
    return opacity;
  };
  const describe = (element) => {
    const scoped = element.closest("[data-scope]");
    return scoped ? `${scoped.getAttribute("data-scope")}.${scoped.getAttribute("data-part") ?? ""}` : element.tagName.toLowerCase();
  };
  const results = [];
  const seen = new Set();
  const judge = (element, kind, text) => {
    if (seen.has(element) || !visible(element)) return;
    seen.add(element);
    const disabled = element.closest("[disabled], [aria-disabled='true'], [data-disabled]") !== null;
    const style = getComputedStyle(element);
    const back = backdrop(element);
    let ink = parse(kind === "icon" ? (style.stroke !== "none" && style.stroke !== "" ? style.stroke : style.color) : style.color);
    if (ink === null) return;
    ink = { ...ink, a: ink.a * effectiveOpacity(element) };
    const size = parseFloat(style.fontSize);
    const weight = Number(style.fontWeight);
    const large = size >= 24 || (size >= 18.66 && weight >= 700);
    const floor = kind === "icon" || large ? 3 : 4.5;
    if (back === null) {
      results.push({ state, kind, where: describe(element), text, onArt: true });
      return;
    }
    const value = ratio(over(ink, back), back);
    results.push({
      state, kind, where: describe(element), text, ratio: Math.round(value * 100) / 100, floor, disabled,
      ink: style.color, back: `rgb(${Math.round(back.r)} ${Math.round(back.g)} ${Math.round(back.b)})`,
    });
  };
  const walker = document.createTreeWalker(document.body, NodeFilter.SHOW_TEXT);
  for (let node = walker.nextNode(); node; node = walker.nextNode()) {
    const text = node.textContent.trim();
    if (!text || !node.parentElement) continue;
    if (node.parentElement.closest("svg, [aria-hidden='true'] canvas, .hub-visually-hidden, [hidden]")) continue;
    judge(node.parentElement, "text", text.slice(0, 40));
  }
  for (const icon of document.querySelectorAll("svg.lucide, [data-part='icon'] > svg")) judge(icon, "icon", "");
  return results;
}

const browser = await chromium.launch({ channel: "msedge", headless: true }).catch(() => chromium.launch({ headless: true }));
const all = [];
for (const look of looks) {
  for (const scenario of scenarios) {
    const page = await browser.newPage({ viewport: { width: 1440, height: 900 } });
    await page.goto(`http://127.0.0.1:${port}/?scenario=${scenario}&look=${look}&locale=${locale}&quality=full`);
    await page.waitForFunction(() => window.__HUB_PREVIEW__?.ready, null, { timeout: 90000 }).catch(() => {});
    await page.evaluate(() => Promise.race([
      Promise.all([window.__HUB_PREVIEW__?.ready, window.__HUB_PREVIEW__?.scenarioReady]),
      new Promise((resolve) => setTimeout(resolve, 20000)),
    ])).catch(() => {});
    await page.waitForTimeout(1200);
    const rows = await page.evaluate(auditPage, "default");
    if (hover) {
      const targets = await page.$$("a[aria-current], [role='menuitem'], [role='option'], [role='tab'], button");
      for (const target of targets.slice(0, 60)) {
        if (!(await target.isVisible().catch(() => false))) continue;
        await target.hover({ timeout: 500 }).catch(() => {});
        rows.push(...(await target.evaluate((element, audit) => {
          // Only the hovered control's own runs are judged in the hover state.
          const results = new Function(`return (${audit})`)()("hover");
          return results.filter((row) => row.where && element.closest("[data-scope]") && row.where.startsWith(element.closest("[data-scope]").getAttribute("data-scope")));
        }, auditPage.toString()).catch(() => [])));
      }
      await page.mouse.move(0, 0);
      await page.keyboard.press("Tab");
      rows.push(...(await page.evaluate(auditPage, "focus")).filter((row) => row.state === "focus"));
    }
    for (const row of rows) all.push({ look, scenario, ...row });
    await page.close();
    const failing = rows.filter((row) => row.ratio !== undefined && !row.disabled && row.ratio < row.floor).length;
    console.log(`${failing === 0 ? "ok " : "LOW"} ${look} ${scenario}: ${rows.length} runs, ${failing} under the floor`);
  }
}
await browser.close();
await mkdir(outDir, { recursive: true });
await writeFile(path.join(outDir, "contrast-report.json"), JSON.stringify(all, null, 2));
const failures = all.filter((row) => row.ratio !== undefined && !row.disabled && row.ratio < row.floor);
const unique = new Map();
for (const row of failures) {
  const key = `${row.look} ${row.state} ${row.where} ${row.kind}`;
  if (!unique.has(key) || unique.get(key).ratio > row.ratio) unique.set(key, row);
}
const lines = [...unique.values()]
  .sort((a, b) => a.ratio - b.ratio)
  .map((row) => `${row.ratio.toFixed(2)} < ${row.floor}  ${row.look}  ${row.scenario}  ${row.state}  ${row.where}  ${row.kind}  "${row.text}"  ${row.ink} on ${row.back}`);
await writeFile(path.join(outDir, "contrast-report.txt"), `${lines.join("\n")}\n`);
console.log(`${failures.length} runs under the floor (${unique.size} distinct); report in ${outDir}`);
process.exitCode = failures.length === 0 ? 0 : 1;
