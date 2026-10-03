import { readFile } from "node:fs/promises";
import { fileURLToPath } from "node:url";
import path from "node:path";
import { validateInventory } from "./inventory-validator.mjs";

const here = path.dirname(fileURLToPath(import.meta.url));
const baseline = JSON.parse(await readFile(path.join(here, "inventory.json"), "utf8"));
const desktopRoot = path.resolve(here, "../..");
const mutations = [
  ["missing portal owner", (value) => { value.entries = value.entries.filter((entry) => entry.sourceComponent !== "src/shared/ui/overlay/HubDialog.tsx"); }, "coverage drift"],
  ["duplicate id", (value) => { value.entries[1].id = value.entries[0].id; }, "duplicate id"],
  ["stale source", (value) => { value.entries[0].sourceComponent = "src/missing.tsx"; }, "path missing"],
  ["invalid enum", (value) => { value.entries[0].classification = "migrated-ish"; }, "invalid classification"],
  ["stale marker", (value) => { value.entries.find((entry) => entry.coverage.length > 0).coverage[0][2] = "aria-modal=\"maybe\""; }, "marker missing"],
  ["missing descriptor-only entry", (value) => { value.entries = value.entries.filter((entry) => entry.id !== "modal.pair-device"); }, "ModalDescriptor inventory drift"],
  ["missing required exception", (value) => { value.entries = value.entries.filter((entry) => entry.id !== "exception.recovery-gate"); }, "required exception missing"],
  ["missing handoff exception", (value) => { value.entries = value.entries.filter((entry) => entry.id !== "exception.onboarding-handoff"); }, "required exception missing"],
  ["retired handoff source", (value) => { value.entries.find((entry) => entry.id === "exception.onboarding-handoff").sourceComponent = "src/features/onboarding/visual/OnboardingHandoff.tsx"; }, "required exception missing"],
  ["removed primitive contract", (value) => { value.entries[0].sourceMarkers = []; }, "invalid required field"],
  ["empty primitive marker", (value) => { value.entries[0].sourceMarkers = [""]; }, "sourceMarkers: invalid source marker"],
  ["whitespace primitive marker", (value) => { value.entries[0].sourceMarkers = [" \t\n"]; }, "sourceMarkers: invalid source marker"],
  ["non-string primitive marker", (value) => { value.entries[0].sourceMarkers = [null]; }, "sourceMarkers: invalid source marker"],
];

for (const [name, mutate, expected] of mutations) {
  const candidate = structuredClone(baseline);
  mutate(candidate);
  const errors = await validateInventory(candidate);
  if (!errors.some((error) => error.includes(expected))) throw new Error(`${name} mutation was not rejected with ${expected}`);
}

const dialogPath = "src/shared/ui/overlay/HubDialog.tsx";
const dialogSource = await readFile(path.join(desktopRoot, dialogPath), "utf8");
const booleanMarker = "aria-modal={staticSpecimen ? undefined : true}";
if (!dialogSource.includes(booleanMarker)) throw new Error("boolean modality fixture drift");
const formattedSource = dialogSource.replace(booleanMarker, "aria-modal =\n          { staticSpecimen ? undefined : true }");
const formattingErrors = await validateInventory(structuredClone(baseline), { [dialogPath]: formattedSource });
if (formattingErrors.length > 0) throw new Error(`formatting-only mutation failed: ${formattingErrors.join("; ")}`);

const commentOnlySource = dialogSource.replace(booleanMarker, "").concat(`\n/* ${booleanMarker} */\n`);
const commentErrors = await validateInventory(structuredClone(baseline), { [dialogPath]: commentOnlySource });
if (!commentErrors.some((error) => error.includes("marker missing") || error.includes("stale coverage"))) throw new Error("comment-only marker was accepted as production coverage");

// Both JSX boolean and string forms must be discovered; a new boolean
// modal cannot silently escape the census after moving into shared primitives.
for (const replacement of ["aria-modal={true}", 'aria-modal="true"']) {
  const source = dialogSource.replace(booleanMarker, replacement);
  const drift = await validateInventory(structuredClone(baseline), { [dialogPath]: source });
  if (!drift.some((error) => error.includes("coverage drift: modal"))) throw new Error(`${replacement} modality was not discovered`);
  const candidate = structuredClone(baseline);
  const coverage = candidate.entries.flatMap((entry) => entry.coverage).find((item) => item[0] === "modal" && item[1] === dialogPath);
  coverage[2] = replacement;
  const errors = await validateInventory(candidate, { [dialogPath]: source });
  if (errors.length > 0) throw new Error(`${replacement} inventory failed: ${errors.join("; ")}`);
}

const handoffPath = "src/features/onboarding/visual/HandoffHost.tsx";
const handoffSource = await readFile(path.join(desktopRoot, handoffPath), "utf8");
const handoffErrors = await validateInventory(structuredClone(baseline), {
  [handoffPath]: handoffSource.replace('<OnboardingStage role="handoff">', '<OnboardingStage role="other">'),
});
if (!handoffErrors.some((error) => error.includes("required exception exception.onboarding-handoff"))) throw new Error("handoff cover contract was not enforced");

const contentSettingsPath = "src/styles/features/content-settings.css";
const contentSettingsSource = await readFile(path.join(desktopRoot, contentSettingsPath), "utf8");
const restoredDeadStyle = contentSettingsSource.concat("\n.content-settings-form { overflow: visible; }\n");
const overrideErrors = await validateInventory(structuredClone(baseline), { [contentSettingsPath]: restoredDeadStyle });
if (!overrideErrors.some((error) => error.includes("content settings retired style drift"))) throw new Error("retired content settings style was accepted");

console.log(`Utility inventory mutation checks passed (${mutations.length + 6}).`);
