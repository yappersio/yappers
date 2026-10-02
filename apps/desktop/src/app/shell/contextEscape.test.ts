import { describe, expect, it } from "vitest";

import { registerContextEscape, runContextEscape } from "./contextEscape";

describe("the context content's own Escape step", () => {
  it("lets the newest content step back first, and nothing else when none asks", () => {
    expect(runContextEscape()).toBe(false);
    const steps: string[] = [];
    const outer = registerContextEscape(() => {
      steps.push("outer");
      return true;
    });
    const inner = registerContextEscape(() => {
      steps.push("inner");
      return true;
    });
    expect(runContextEscape()).toBe(true);
    inner();
    expect(runContextEscape()).toBe(true);
    outer();
    expect(runContextEscape()).toBe(false);
    expect(steps).toEqual(["inner", "outer"]);
  });

  it("passes an Escape the content declines on to the column", () => {
    const release = registerContextEscape(() => false);
    expect(runContextEscape()).toBe(false);
    release();
  });
});
