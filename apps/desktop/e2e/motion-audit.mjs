// Motion audit (#178 phase 1): scans the shipped frontend for animations of properties the
// compositor cannot run by itself. CSS is read for `transition` / `transition-property` targets and
// for every declaration inside `@keyframes`; TS/TSX for WAAPI `animate(...)` keyframes, Motion
// `animate={{...}}` objects and direct `requestAnimationFrame` style writes. The guard test
// (`src/app/motionAudit.test.ts`) fails when a new occurrence is not in the allowlist, so a future
// animation of `width`, `top`, `filter` and the like cannot slip in unnoticed.
//
// The allowlist is one entry per remaining occurrence family, each with its written reason. Test
// files are skipped: they do not ship.

import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const NON_COMPOSITOR = new Set([
  "width", "height", "min-width", "max-width", "min-height", "max-height",
  "inline-size", "block-size", "min-inline-size", "max-inline-size",
  "min-block-size", "max-block-size",
  "top", "right", "bottom", "left",
  "inset", "inset-block", "inset-inline", "inset-block-start", "inset-block-end",
  "inset-inline-start", "inset-inline-end",
  "margin", "margin-top", "margin-right", "margin-bottom", "margin-left",
  "margin-block", "margin-inline", "margin-block-start", "margin-block-end",
  "margin-inline-start", "margin-inline-end",
  "padding", "padding-top", "padding-right", "padding-bottom", "padding-left",
  "padding-block", "padding-inline", "padding-block-start", "padding-block-end",
  "padding-inline-start", "padding-inline-end",
  "border-width", "border-top-width", "border-right-width", "border-bottom-width",
  "border-left-width",
  "font-size", "line-height", "letter-spacing",
  "background-position", "background-size", "background-position-x", "background-position-y",
  "clip-path", "mask", "mask-image", "mask-position", "mask-size",
  "filter", "backdrop-filter", "box-shadow", "text-shadow",
  "outline", "outline-width", "outline-offset",
  "grid-template-columns", "grid-template-rows",
  "gap", "row-gap", "column-gap", "flex-basis",
]);

const SKIP = new Set(["node_modules", "target", ".vite", "dist", "build", ".ui-local"]);

function kebab(value) {
  return value.replace(/[A-Z]/g, (letter) => `-${letter.toLowerCase()}`);
}

function lineOf(text, index) {
  return text.slice(0, index).split("\n").length;
}

function filesUnder(root, output = []) {
  for (const entry of fs.readdirSync(root, { withFileTypes: true })) {
    if (entry.isDirectory()) {
      if (!SKIP.has(entry.name)) filesUnder(path.join(root, entry.name), output);
      continue;
    }
    if (!/\.(css|ts|tsx)$/u.test(entry.name)) continue;
    if (/\.(test|spec)\./u.test(entry.name)) continue;
    output.push(path.join(root, entry.name));
  }
  return output;
}

function selectorBefore(text, index) {
  let at = index;
  while (at >= 0) {
    if (text[at] === "{") {
      let start = at - 1;
      while (start >= 0 && text[start] !== "}" && text[start] !== "{" && text[start] !== ";") start -= 1;
      return text.slice(start + 1, at).replace(/\/\*[\s\S]*?\*\//gu, "").replace(/\s+/gu, " ").trim().slice(0, 120);
    }
    at -= 1;
  }
  return "";
}

function lineContext(text, index) {
  const start = text.lastIndexOf("\n", index) + 1;
  const end = text.indexOf("\n", index);
  return text.slice(start, end === -1 ? text.length : end).trim().slice(0, 120);
}

function balancedAt(text, openIndex, open = "(", close = ")") {
  let depth = 0;
  for (let index = openIndex; index < text.length; index += 1) {
    const character = text[index];
    if (character === open) depth += 1;
    else if (character === close) {
      depth -= 1;
      if (depth === 0) return text.slice(openIndex, index + 1);
    }
  }
  return null;
}

function scanCss(text, file, add) {
  const transition = /(?:^|[;{])\s*(?:transition|transition-property)\s*:\s*([^;}]+)[;}]/gu;
  for (const match of text.matchAll(transition)) {
    const declared = match[1].split(",").map((entry) => entry.trim().split(/\s+/u)[0]);
    for (const raw of declared) {
      const property = raw.replace(/^-(?:webkit|moz|ms|o)-/u, "");
      if (property !== "all" && !NON_COMPOSITOR.has(property)) continue;
      add({
        file,
        kind: "transition",
        property: property === "all" ? "*" : property,
        context: selectorBefore(text, match.index),
        line: lineOf(text, match.index),
      });
    }
  }
  const keyframes = /@keyframes\s+([\w-]+)\s*\{/gu;
  for (const match of text.matchAll(keyframes)) {
    const start = match.index + match[0].length;
    let depth = 1;
    let end = start;
    while (end < text.length && depth > 0) {
      if (text[end] === "{") depth += 1;
      else if (text[end] === "}") depth -= 1;
      end += 1;
    }
    const body = text.slice(start, end - 1);
    for (const declaration of body.matchAll(/(?:^|[;{])\s*([a-zA-Z-]+)\s*:/gu)) {
      const property = declaration[1].replace(/^-(?:webkit|moz|ms|o)-/u, "");
      if (!NON_COMPOSITOR.has(property)) continue;
      add({
        file,
        kind: "keyframes",
        property,
        context: `@keyframes ${match[1]}`,
        line: lineOf(text, match.index),
      });
    }
  }
}

function scanTs(text, file, add) {
  const animate = /\.animate\s*\(/gu;
  for (const match of text.matchAll(animate)) {
    const body = balancedAt(text, text.indexOf("(", match.index));
    if (body === null) continue;
    const context = lineContext(text, match.index);
    for (const property of body.matchAll(/([a-zA-Z-]+)\s*:/gu)) {
      const name = kebab(property[1]);
      if (!NON_COMPOSITOR.has(name)) continue;
      add({ file, kind: "waapi", property: name, context, line: lineOf(text, match.index) });
    }
  }
  const motion = /animate\s*=\s*\{\{/gu;
  for (const match of text.matchAll(motion)) {
    const open = text.indexOf("{", match.index);
    const body = balancedAt(text, open, "{", "}");
    if (body === null) continue;
    const context = lineContext(text, match.index);
    for (const property of body.matchAll(/([a-zA-Z-]+)\s*:/gu)) {
      const name = kebab(property[1]);
      if (!NON_COMPOSITOR.has(name)) continue;
      add({ file, kind: "motion", property: name, context, line: lineOf(text, match.index) });
    }
  }
  const raf = /requestAnimationFrame\s*\(/gu;
  for (const match of text.matchAll(raf)) {
    const body = balancedAt(text, text.indexOf("(", match.index));
    if (body === null) continue;
    const context = lineContext(text, match.index);
    for (const property of body.matchAll(/\.style\.([a-zA-Z-]+)\s*=/gu)) {
      const name = kebab(property[1]);
      if (!NON_COMPOSITOR.has(name)) continue;
      add({ file, kind: "raf", property: name, context, line: lineOf(text, match.index) });
    }
  }
}

function keyOf(occurrence) {
  return `${occurrence.file}|${occurrence.kind}|${occurrence.property}|${occurrence.context}`;
}

/**
 * Scans `root` and checks every occurrence against `allowlist.entries`. The report keeps the first
 * line where a key appears and how many times it occurs.
 */
export function scanMotion(root, allowlist = { entries: [] }) {
  const occurrences = new Map();
  for (const absolute of filesUnder(root)) {
    const file = path.relative(process.cwd(), absolute).replaceAll("\\", "/");
    const text = fs.readFileSync(absolute, "utf8");
    const add = (occurrence) => {
      const key = keyOf(occurrence);
      const found = occurrences.get(key);
      if (found === undefined) occurrences.set(key, { ...occurrence, key, count: 1 });
      else found.count += 1;
    };
    if (absolute.endsWith(".css")) scanCss(text, file, add);
    else scanTs(text, file, add);
  }
  const allowed = new Map(allowlist.entries.map((entry) => [entry.key, entry.reason]));
  const rows = [...occurrences.values()].sort((left, right) =>
    left.file.localeCompare(right.file) || left.line - right.line ||
    left.property.localeCompare(right.property));
  for (const row of rows) {
    row.allowed = allowed.get(row.key) ?? null;
    row.reason = row.allowed ?? null;
  }
  const used = new Set(rows.filter((row) => row.allowed !== null).map((row) => row.key));
  return {
    files: new Set(rows.map((row) => row.file)).size,
    occurrences: rows,
    newKeys: rows.filter((row) => row.allowed === null).map((row) => row.key),
    unusedKeys: allowlist.entries.map((entry) => entry.key).filter((key) => !used.has(key)),
  };
}

/** The Markdown report written by the script and the guard test. */
export function renderReport(result) {
  const lines = [
    "# Motion audit",
    "",
    `Scanned ${result.files} files with animated properties; ${result.occurrences.length} occurrence families.`,
    "",
    "A key is `file|kind|property|context`; the count is the number of occurrences of that key.",
    "",
    "| File | Line | Kind | Property | Context | Count | Allowlisted | Reason |",
    "| --- | ---: | --- | --- | --- | ---: | --- | --- |",
  ];
  for (const row of result.occurrences) {
    const escape = (value) => String(value).replaceAll("|", "\\|");
    lines.push(`| ${escape(row.file)} | ${row.line} | ${row.kind} | ${row.property} | ${escape(row.context)} | ${row.count} | ${row.allowed === null ? "no" : "yes"} | ${escape(row.reason ?? "")} |`);
  }
  lines.push("", "## New occurrences", "");
  if (result.newKeys.length === 0) lines.push("None.");
  else for (const key of result.newKeys) lines.push(`- ${key}`);
  lines.push("", "## Allowlist entries not used", "");
  if (result.unusedKeys.length === 0) lines.push("None.");
  else for (const key of result.unusedKeys) lines.push(`- ${key}`);
  return `${lines.join("\n")}\n`;
}

if (process.argv[1] === fileURLToPath(import.meta.url)) {
  const args = process.argv.slice(2);
  const value = (name) => {
    const index = args.indexOf(name);
    return index === -1 ? null : args[index + 1] ?? null;
  };
  const root = value("--root") ?? path.join(path.dirname(fileURLToPath(import.meta.url)), "..", "src");
  const allowlistPath = value("--allowlist") ??
    path.join(path.dirname(fileURLToPath(import.meta.url)), "motion-audit.allowlist.json");
  const reportPath = value("--report") ??
    path.join(path.dirname(fileURLToPath(import.meta.url)), "..", "target", "ds-batch6", "5-animation-audit", "scan-report.md");
  const allowlist = JSON.parse(fs.readFileSync(allowlistPath, "utf8"));
  const result = scanMotion(root, allowlist);
  fs.mkdirSync(path.dirname(reportPath), { recursive: true });
  fs.writeFileSync(reportPath, renderReport(result), "utf8");
  console.log(`Motion audit: ${result.occurrences.length} occurrence families, ${result.newKeys.length} new.`);
  console.log(reportPath);
  if (args.includes("--check") && result.newKeys.length > 0) process.exitCode = 1;
}
