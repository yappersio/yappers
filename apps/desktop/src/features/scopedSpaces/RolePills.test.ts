import { describe, expect, it } from "vitest";

import { fittingRoles } from "./RolePills";

describe("member role chips", () => {
  it("recovers the single label when the row grows beyond the counter", () => {
    expect([0, 24, 63, 64, 200].map(width => fittingRoles(width, [64], [], 4)))
      .toEqual([0, 0, 0, 1, 1]);
  });

  it("reserves the counter and gap only when the second chip is hidden", () => {
    expect([60, 68, 107, 108, 120].map(width => fittingRoles(width, [44, 60], [20], 4)))
      .toEqual([0, 1, 1, 2, 2]);
  });

  it("fits the longest prefix with the actual hidden count as the row shrinks and grows", () => {
    const roles = Array<number>(11).fill(30);
    const counters = [...Array<number>(9).fill(20), 28];
    expect([370, 88, 62, 61, 122, 370].map(width => fittingRoles(width, roles, counters, 4)))
      .toEqual([11, 2, 1, 0, 3, 11]);
  });
});
