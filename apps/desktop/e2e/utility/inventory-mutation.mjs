import { readFile } from "node:fs/promises";
import { fileURLToPath } from "node:url";
import path from "node:path";
import { validateInventory } from "./inventory-validator.mjs";

const here = path.dirname(fileURLToPath(import.meta.url));
const baseline = JSON.parse(await readFile(path.join(here, "inventory.json"), "utf8"));
const mutations = [
  ["missing entry", (value) => value.entries.shift(), "coverage drift"],
  ["duplicate id", (value) => { value.entries[1].id = value.entries[0].id; }, "duplicate id"],
  ["stale source", (value) => { value.entries[0].sourceComponent = "src/missing.tsx"; }, "path missing"],
  ["invalid enum", (value) => { value.entries[0].classification = "migrated-ish"; }, "invalid classification"],
  ["stale marker", (value) => { value.entries[0].coverage[0][2] = "aria-modal=\"maybe\""; }, "marker missing"],
];

for (const [name, mutate, expected] of mutations) {
  const candidate = structuredClone(baseline);
  mutate(candidate);
  const errors = await validateInventory(candidate);
  if (!errors.some((error) => error.includes(expected))) throw new Error(`${name} mutation was not rejected with ${expected}`);
}
console.log(`Utility inventory mutation checks passed (${mutations.length}).`);
