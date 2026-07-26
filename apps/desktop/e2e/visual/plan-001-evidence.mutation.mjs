import assert from "node:assert/strict";
import {
  assertEvidenceMatches,
  buildEvidenceManifest,
  loadBaselineState,
} from "./plan-001-evidence.mjs";

const state = await loadBaselineState();
const expected = await buildEvidenceManifest(state);

assert.doesNotThrow(() => {
  assertEvidenceMatches(structuredClone(expected), expected);
}, "an unchanged generated manifest should validate");

const mutations = [
  {
    name: "environment",
    mutate(manifest) {
      manifest.environment.chromium.version = "manual-drift";
    },
  },
  {
    name: "gap evidence",
    mutate(manifest) {
      manifest.openGaps[0].evidence.scrollWidth += 1;
    },
  },
  {
    name: "gap owner",
    mutate(manifest) {
      manifest.openGaps[1].owner = "untracked-owner";
    },
  },
  {
    name: "command result",
    mutate(manifest) {
      manifest.commands[6].result = "passed";
    },
  },
  {
    name: "review state",
    mutate(manifest) {
      manifest.review.state = "approved";
    },
  },
  {
    name: "scenario route",
    mutate(manifest) {
      manifest.baselines[0].route = "/manual-drift";
    },
  },
  {
    name: "scenario fixture",
    mutate(manifest) {
      manifest.baselines[0].fixture = "manual-drift";
    },
  },
  {
    name: "scenario group",
    mutate(manifest) {
      manifest.baselines[0].group = "manual-drift";
    },
  },
  {
    name: "scenario mode",
    mutate(manifest) {
      manifest.baselines[0].mode.reducedMotion =
        !manifest.baselines[0].mode.reducedMotion;
    },
  },
];

for (const mutation of mutations) {
  const candidate = structuredClone(expected);
  mutation.mutate(candidate);
  assert.throws(
    () => assertEvidenceMatches(candidate, expected),
    { name: "AssertionError" },
    `${mutation.name} mutation should fail evidence validation`,
  );
}

console.log(
  `Plan 001 evidence mutation tests passed (${mutations.length} metadata mutations rejected).`,
);
