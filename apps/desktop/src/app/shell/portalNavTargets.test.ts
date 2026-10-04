import { describe, expect, it } from "vitest";
import { portalNavTargets } from "./portalNavTargets";
describe("portal nav ownership", () => {
  const parts = ["surface", "header", "content", "identity-footer", "optional-frame"];
  it("registers one Horizon box so descendants share one transform, opacity and restore owner", () => {
    expect(portalNavTargets(parts, "nav-box", true)).toEqual(["nav-box"]);
    expect(parts).toEqual(["surface", "header", "content", "identity-footer", "optional-frame"]);
  });
  it("keeps the exact existing part order and optional frame for every other pack", () => {
    expect(portalNavTargets(parts, "nav-box", false)).toEqual(parts);
    expect(portalNavTargets(parts, null, false)).toEqual(parts);
  });
  it("does not guess a partial Horizon cohort when its connected box is unavailable", () => {
    expect(portalNavTargets(parts, null, true)).toEqual([]);
  });
});
