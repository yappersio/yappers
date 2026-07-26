import { readFile } from "node:fs/promises";
import { fileURLToPath } from "node:url";
import path from "node:path";
import { validateInventory } from "./inventory-validator.mjs";

const here = path.dirname(fileURLToPath(import.meta.url));
const baseline = JSON.parse(await readFile(path.join(here, "inventory.json"), "utf8"));
const desktopRoot = path.resolve(here, "../..");
const mutations = [
  ["missing entry", (value) => value.entries.shift(), "coverage drift"],
  ["duplicate id", (value) => { value.entries[1].id = value.entries[0].id; }, "duplicate id"],
  ["stale source", (value) => { value.entries[0].sourceComponent = "src/missing.tsx"; }, "path missing"],
  ["invalid enum", (value) => { value.entries[0].classification = "migrated-ish"; }, "invalid classification"],
  ["stale marker", (value) => { value.entries[0].coverage[0][2] = "aria-modal=\"maybe\""; }, "marker missing"],
  ["missing descriptor-only entry", (value) => { value.entries = value.entries.filter((entry) => entry.id !== "modal.pair-device"); }, "ModalDescriptor inventory drift"],
  ["missing required exception", (value) => { value.entries = value.entries.filter((entry) => entry.id !== "exception.recovery-gate"); }, "required exception missing"],
];

for (const [name, mutate, expected] of mutations) {
  const candidate = structuredClone(baseline);
  mutate(candidate);
  const errors = await validateInventory(candidate);
  if (!errors.some((error) => error.includes(expected))) throw new Error(`${name} mutation was not rejected with ${expected}`);
}

const commandPath = "src/app/command/CommandSurface.tsx";
const commandSource = await readFile(path.join(desktopRoot, commandPath), "utf8");
const formattedSource = commandSource.replace('aria-modal="true"', 'aria-modal =\n          "true"');
const formattingErrors = await validateInventory(structuredClone(baseline), { [commandPath]: formattedSource });
if (formattingErrors.length > 0) throw new Error(`formatting-only mutation failed: ${formattingErrors.join("; ")}`);

const commentOnlySource = commandSource.replace('aria-modal="true"', "").concat('\n/* aria-modal="true" */\n');
const commentErrors = await validateInventory(structuredClone(baseline), { [commandPath]: commentOnlySource });
if (!commentErrors.some((error) => error.includes("marker missing") || error.includes("stale coverage"))) throw new Error("comment-only marker was accepted as production coverage");

const contentSettingsPath = "src/styles/features/content-settings.css";
const contentSettingsSource = await readFile(path.join(desktopRoot, contentSettingsPath), "utf8");
const unrelatedVisibleSource = contentSettingsSource.replace(
  /(\.content-contribution-section\s+\.content-settings-form\s*\{[^{}]*?)overflow\s*:\s*visible\s*;/,
  "$1overflow: hidden;",
).concat("\n.unrelated-scroll-test { overflow: visible; }\n");
const overrideErrors = await validateInventory(structuredClone(baseline), { [contentSettingsPath]: unrelatedVisibleSource });
if (!overrideErrors.some((error) => error.includes("content settings override rule drift"))) throw new Error("unrelated overflow: visible satisfied content settings override");

console.log(`Utility inventory mutation checks passed (${mutations.length + 3}).`);
