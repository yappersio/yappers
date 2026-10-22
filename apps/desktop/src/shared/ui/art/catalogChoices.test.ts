import { describe, expect, it } from "vitest";

import { backdropChoices } from "./catalogChoices";

describe("catalog picker choices", () => {
  it("keeps four generated scenes selectable and appends the whole per-look catalog", () => {
    const options = backdropChoices("space-1", "horizon-dark");
    expect(options).toHaveLength(53);
    expect(options.slice(0, 4).map(({ place }) => place)).toEqual(
      [0, 1, 2, 3].map((variant) => ({ kind: "generated", seed: "space-1", variant })),
    );
    expect(options.filter(({ group }) => group === "regions")).toHaveLength(5);
    expect(backdropChoices("account-1", "lens-light")).toHaveLength(48);
    expect(backdropChoices("account-1", "relay-dark")).toHaveLength(52);
  });

  it("offers the catalog alone without a seed", () => {
    const options = backdropChoices(null, "horizon-dark");
    expect(options).toHaveLength(49);
    expect(options.every(({ place }) => place.kind === "catalog")).toBe(true);
  });
});
