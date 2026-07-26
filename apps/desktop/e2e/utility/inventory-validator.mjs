import { readFile } from "node:fs/promises";
import { fileURLToPath } from "node:url";
import path from "node:path";

const utilityDir = path.dirname(fileURLToPath(import.meta.url));
const desktopRoot = path.resolve(utilityDir, "../..");
const inventoryPath = path.join(utilityDir, "inventory.json");

const allowed = {
  semanticKind: new Set(["modal", "inspector", "sheet", "feedback-host", "feedback-publisher", "portal", "scroll-owner", "exception"]),
  classification: new Set(["conforming", "frame-only", "semantic-exception"]),
  compactBehavior: new Set(["blocking-fit", "same-session-sheet", "local-popover", "unchanged", "route-scroll"]),
  phase002Invariant: new Set(["preserve-modal-session-focus", "preserve-utility-slot-focus", "preserve-canvas-geometry", "preserve-message-anchoring", "no-modal-contract"]),
};
const discovery = {
  modal: { extensions: [".tsx"], pattern: /aria-modal="true"/g, marker: 'aria-modal="true"' },
  portal: { extensions: [".tsx"], pattern: /<HubPortal>/g, marker: "<HubPortal>" },
  "create-portal": { extensions: [".tsx"], pattern: /createPortal\(/g, marker: "createPortal(" },
  fixed: { extensions: [".css"], pattern: /position:\s*fixed\s*;/g, marker: "position: fixed;" },
  scroll: { extensions: [".css"], pattern: /overflow(?:-x|-y)?:\s*(?:auto|scroll)\s*;/g },
  "feedback-publisher": { extensions: [".tsx"], pattern: /feedbackStore\.getState\(\)\.publish\(/g, marker: "feedbackStore.getState().publish(" },
  "feedback-host": { extensions: [".tsx"], pattern: /<FeedbackHost\s*\/>/g, marker: "<FeedbackHost />" },
};

export async function validateInventory(candidate = undefined) {
  const inventory = candidate ?? JSON.parse(await readFile(inventoryPath, "utf8"));
  const errors = [];
  if (inventory.version !== 1 || inventory.phase !== "003" || !Array.isArray(inventory.entries)) errors.push("invalid inventory header");
  const ids = new Set();
  const declared = new Map();
  for (const [index, entry] of (inventory.entries ?? []).entries()) {
    const at = `entries[${index}]`;
    if (typeof entry.id !== "string" || entry.id === "") errors.push(`${at}: missing id`);
    else if (ids.has(entry.id)) errors.push(`${at}: duplicate id ${entry.id}`);
    else ids.add(entry.id);
    for (const field of Object.keys(allowed)) if (!allowed[field].has(entry[field])) errors.push(`${at}: invalid ${field}`);
    if (typeof entry.targetPrimitive !== "string" || !Array.isArray(entry.styleOwners) || !Array.isArray(entry.nonGoals) || !Array.isArray(entry.coverage)) errors.push(`${at}: invalid required field`);
    await requireMarker(entry.sourceComponent, ".", `${at}.sourceComponent`, errors);
    for (const owner of entry.styleOwners ?? []) await requireMarker(owner, ".", `${at}.styleOwners`, errors);
    for (const coverage of entry.coverage ?? []) {
      if (!Array.isArray(coverage) || coverage.length !== 4 || discovery[coverage[0]] === undefined || !Number.isInteger(coverage[3]) || coverage[3] < 1) {
        errors.push(`${at}: invalid coverage tuple`);
        continue;
      }
      const [kind, source, marker, count] = coverage;
      await requireMarker(source, marker, `${at}.coverage`, errors);
      const key = `${kind}\0${source}\0${marker}`;
      declared.set(key, (declared.get(key) ?? 0) + count);
    }
  }
  const actual = await discoverProductionMarkers();
  for (const [key, count] of actual) if (declared.get(key) !== count) errors.push(`coverage drift: ${formatKey(key)} expected ${count}, inventoried ${declared.get(key) ?? 0}`);
  for (const [key, count] of declared) if (actual.get(key) !== count) errors.push(`stale coverage: ${formatKey(key)} inventoried ${count}, found ${actual.get(key) ?? 0}`);
  return errors;
}

async function requireMarker(relativePath, marker, label, errors) {
  if (typeof relativePath !== "string" || relativePath.includes("..") || path.isAbsolute(relativePath)) {
    errors.push(`${label}: invalid path`);
    return;
  }
  try {
    const source = await readFile(path.join(desktopRoot, relativePath), "utf8");
    if (marker !== "." && !source.includes(marker)) errors.push(`${label}: marker missing in ${relativePath}`);
  } catch {
    errors.push(`${label}: path missing ${relativePath}`);
  }
}

async function discoverProductionMarkers() {
  const files = await walk(path.join(desktopRoot, "src"));
  const found = new Map();
  for (const [kind, rule] of Object.entries(discovery)) {
    for (const absolutePath of files) {
      if (!rule.extensions.includes(path.extname(absolutePath)) || absolutePath.includes(".test.") || absolutePath.includes(`${path.sep}test${path.sep}`)) continue;
      const relativePath = path.relative(desktopRoot, absolutePath).replaceAll("\\", "/");
      const source = await readFile(absolutePath, "utf8");
      const matches = [...source.matchAll(rule.pattern)];
      for (const match of matches) {
        const marker = rule.marker ?? match[0].replace(/\s+/g, " ");
        const key = `${kind}\0${relativePath}\0${marker}`;
        found.set(key, (found.get(key) ?? 0) + 1);
      }
    }
  }
  return found;
}

async function walk(directory) {
  const { readdir } = await import("node:fs/promises");
  const entries = await readdir(directory, { withFileTypes: true });
  const nested = await Promise.all(entries.map((entry) => {
    const item = path.join(directory, entry.name);
    return entry.isDirectory() ? walk(item) : [item];
  }));
  return nested.flat();
}

function formatKey(key) {
  const [kind, source, marker] = key.split("\0");
  return `${kind} ${source} ${JSON.stringify(marker)}`;
}

if (process.argv[1] === fileURLToPath(import.meta.url)) {
  const errors = await validateInventory();
  if (errors.length > 0) {
    console.error(`Utility inventory invalid (${errors.length}):\n${errors.map((error) => `- ${error}`).join("\n")}`);
    process.exitCode = 1;
  } else {
    console.log("Utility inventory valid.");
  }
}
