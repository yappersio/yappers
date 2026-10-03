import { readFile } from "node:fs/promises";
import { fileURLToPath } from "node:url";
import path from "node:path";

const utilityDir = path.dirname(fileURLToPath(import.meta.url));
const desktopRoot = path.resolve(utilityDir, "../..");
const inventoryPath = path.join(utilityDir, "inventory.json");
const descriptorPath = "src/state/utility/utilityStore.ts";

const allowed = {
  semanticKind: new Set(["modal", "inspector", "sheet", "feedback-host", "feedback-publisher", "portal", "scroll-owner", "exception"]),
  classification: new Set(["conforming", "frame-only", "semantic-exception"]),
  compactBehavior: new Set(["blocking-fit", "same-session-sheet", "local-popover", "unchanged", "route-scroll"]),
  phase002Invariant: new Set(["preserve-modal-session-focus", "preserve-utility-slot-focus", "preserve-canvas-geometry", "preserve-message-anchoring", "no-modal-contract"]),
};
const discovery = {
  modal: { extensions: [".tsx"], pattern: /aria-modal\s*=\s*(?:"true"|\{[^}]+\})/g },
  "floating-portal": {
    extensions: [".tsx"],
    pattern: /<\s*FloatingPortal(?:\s[^>]*)?>/g,
    marker: "FloatingPortal",
  },
  "create-portal": { extensions: [".tsx"], pattern: /createPortal\s*\(/g, marker: "createPortal(" },
  fixed: { extensions: [".css"], pattern: /position\s*:\s*fixed\s*;/g, marker: "position: fixed;" },
  scroll: { extensions: [".css"], pattern: /overflow(?:-x|-y)?\s*:\s*(?:auto|scroll)\s*;/g },
  "feedback-publisher": { extensions: [".tsx"], pattern: /feedbackStore\s*\.\s*getState\s*\(\s*\)\s*\.\s*publish\s*\(/g, marker: "feedbackStore.getState().publish(" },
  "feedback-host": { extensions: [".tsx"], pattern: /<\s*FeedbackHost\s*\/\s*>/g, marker: "<FeedbackHost />" },
};
const requiredExceptions = [
  ["modal.command", "src/app/command/CommandSurface.tsx", "export function CommandSurface"],
  ["exception.recovery-gate", "src/features/recovery/AccountRecoveryGate.tsx", "export function AccountRecoveryGate"],
  ["portal.canvas-drag-ghost", "src/features/messages/canvas/CanvasViewport.tsx", 'data-part="drag-ghost"'],
  // P10 replaced OnboardingHandoff with the portal director's HandoffHost;
  // it still owns the cover and must never be treated as a generic dialog.
  ["exception.onboarding-handoff", "src/features/onboarding/visual/HandoffHost.tsx", '<OnboardingStage role="handoff">'],
  ["portal.hub-menu", "src/shared/ui/primitive/HubMenu.tsx", "export function HubMenu"],
];

export async function validateInventory(candidate = undefined, sourceOverrides = {}) {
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
    if (entry.descriptorKind !== null && typeof entry.descriptorKind !== "string") errors.push(`${at}: invalid descriptorKind`);
    if (typeof entry.targetPrimitive !== "string" || !Array.isArray(entry.styleOwners) || !Array.isArray(entry.nonGoals) || !Array.isArray(entry.coverage) || !Array.isArray(entry.sourceMarkers) || entry.sourceMarkers.length === 0) errors.push(`${at}: invalid required field`);
    await requireMarker(entry.sourceComponent, ".", `${at}.sourceComponent`, errors, sourceOverrides);
    for (const marker of entry.sourceMarkers ?? []) {
      if (typeof marker !== "string" || marker.trim() === "") {
        errors.push(`${at}.sourceMarkers: invalid source marker`);
        continue;
      }
      await requireMarker(entry.sourceComponent, marker, `${at}.sourceMarkers`, errors, sourceOverrides);
    }
    for (const owner of entry.styleOwners ?? []) await requireMarker(owner, ".", `${at}.styleOwners`, errors, sourceOverrides);
    for (const coverage of entry.coverage ?? []) {
      if (!Array.isArray(coverage) || coverage.length !== 4 || discovery[coverage[0]] === undefined || !Number.isInteger(coverage[3]) || coverage[3] < 1) {
        errors.push(`${at}: invalid coverage tuple`);
        continue;
      }
      const [kind, source, marker, count] = coverage;
      await requireMarker(source, marker, `${at}.coverage`, errors, sourceOverrides);
      const key = `${kind}\0${source}\0${normalizeSyntax(marker)}`;
      declared.set(key, (declared.get(key) ?? 0) + count);
    }
  }
  await validateDescriptorKinds(inventory.entries ?? [], errors, sourceOverrides);
  for (const [id, source, marker] of requiredExceptions) {
    const entry = (inventory.entries ?? []).find((candidateEntry) => candidateEntry.id === id);
    if (entry === undefined || entry.sourceComponent !== source || entry.classification !== "semantic-exception") errors.push(`required exception missing: ${id}`);
    else await requireMarker(source, marker, `required exception ${id}`, errors, sourceOverrides);
  }
  const contentSettings = (inventory.entries ?? []).find((entry) => entry.id === "scroll.content-settings");
  if (contentSettings?.targetPrimitive !== "SettingsPage" || contentSettings.scrollOwner !== null) errors.push("content settings shared page classification drift");
  await requireMarker(contentSettings?.sourceComponent, "<SettingsPage", "content settings shared page", errors, sourceOverrides);
  // P1 removed the dead local overflow owner. Reintroducing any rule here
  // would create a second owner beside the shared settings page.
  if (stripComments(await readSource("src/styles/features/content-settings.css", sourceOverrides)).trim() !== "") errors.push("content settings retired style drift");
  const actual = await discoverProductionMarkers(sourceOverrides);
  for (const [key, count] of actual) if (declared.get(key) !== count) errors.push(`coverage drift: ${formatKey(key)} expected ${count}, inventoried ${declared.get(key) ?? 0}`);
  for (const [key, count] of declared) if (actual.get(key) !== count) errors.push(`stale coverage: ${formatKey(key)} inventoried ${count}, found ${actual.get(key) ?? 0}`);
  return errors;
}

async function requireMarker(relativePath, marker, label, errors, sourceOverrides) {
  if (typeof relativePath !== "string" || relativePath.includes("..") || path.isAbsolute(relativePath)) {
    errors.push(`${label}: invalid path`);
    return;
  }
  try {
    const source = await readSource(relativePath, sourceOverrides);
    if (marker !== "." && !normalizeSyntax(stripComments(source)).includes(normalizeSyntax(marker))) errors.push(`${label}: marker missing in ${relativePath}`);
  } catch {
    errors.push(`${label}: path missing ${relativePath}`);
  }
}

async function discoverProductionMarkers(sourceOverrides) {
  const files = await walk(path.join(desktopRoot, "src"));
  const found = new Map();
  for (const [kind, rule] of Object.entries(discovery)) {
    for (const absolutePath of files) {
      if (!rule.extensions.includes(path.extname(absolutePath)) || absolutePath.includes(".test.") || absolutePath.includes(`${path.sep}test${path.sep}`)) continue;
      const relativePath = path.relative(desktopRoot, absolutePath).replaceAll("\\", "/");
      const source = stripComments(await readSource(relativePath, sourceOverrides));
      const matches = [...source.matchAll(rule.pattern)];
      for (const match of matches) {
        const marker = normalizeSyntax(rule.marker ?? match[0]);
        const key = `${kind}\0${relativePath}\0${marker}`;
        found.set(key, (found.get(key) ?? 0) + 1);
      }
    }
  }
  return found;
}

async function validateDescriptorKinds(entries, errors, sourceOverrides) {
  const source = stripComments(await readSource(descriptorPath, sourceOverrides));
  for (const [typeName, semanticKind] of [["ModalDescriptor", "modal"], ["InspectorDescriptor", "inspector"]]) {
    const start = source.indexOf(`export type ${typeName}`);
    const end = source.indexOf("\n\nexport ", start + 1);
    if (start < 0 || end < 0) {
      errors.push(`descriptor block missing: ${typeName}`);
      continue;
    }
    const expected = [...source.slice(start, end).matchAll(/kind\s*:\s*"([^"]+)"/g)].map((match) => match[1]).sort();
    const actual = entries.filter((entry) => entry.semanticKind === semanticKind && entry.descriptorKind !== null).map((entry) => entry.descriptorKind).sort();
    if (new Set(actual).size !== actual.length || JSON.stringify(actual) !== JSON.stringify(expected)) errors.push(`${typeName} inventory drift: expected ${expected.join(",")}; inventoried ${actual.join(",")}`);
  }
}

async function readSource(relativePath, sourceOverrides) {
  if (Object.hasOwn(sourceOverrides, relativePath)) return sourceOverrides[relativePath];
  return readFile(path.join(desktopRoot, relativePath), "utf8");
}

function stripComments(source) {
  return source.replace(/\/\*[\s\S]*?\*\//g, "").replace(/(^|[^:])\/\/.*$/gm, "$1");
}

function normalizeSyntax(value) {
  return value.replace(/\s+/g, "");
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
