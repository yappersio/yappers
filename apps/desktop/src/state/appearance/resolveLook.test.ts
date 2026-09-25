import { describe, expect, it } from "vitest";

import { resolveLook } from "./resolveLook";

describe("resolveLook", () => {
  it("a fixed look ignores Windows", () => {
    expect(resolveLook({ kind: "fixed", look: "lens-light" }, true)).toBe("lens-light");
    expect(resolveLook({ kind: "fixed", look: "lens-light" }, false)).toBe("lens-light");
  });

  it("auto follows Windows light and dark", () => {
    const selection = { kind: "auto", day: "sky-light", night: "night-dark" } as const;
    expect(resolveLook(selection, false)).toBe("sky-light");
    expect(resolveLook(selection, true)).toBe("night-dark");
  });
});
