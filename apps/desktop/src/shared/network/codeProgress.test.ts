import { describe, expect, it } from "vitest";

import { CODE_PUBLISHING_AFTER_MS, CODE_SLOW_AFTER_MS, codeStep, nextCodeStepAt } from "./codeProgress";

describe("codeStep", () => {
  it("says connecting while the network starts", () => {
    expect(codeStep("connecting", 0)).toBe("connecting");
    expect(codeStep("connecting", CODE_SLOW_AFTER_MS - 1)).toBe("connecting");
  });
  it("prepares, then publishes, once the network runs", () => {
    expect(codeStep("ready", 0)).toBe("preparing");
    expect(codeStep("ready", CODE_PUBLISHING_AFTER_MS - 1)).toBe("preparing");
    expect(codeStep("ready", CODE_PUBLISHING_AFTER_MS)).toBe("publishing");
  });
  it("turns slow at the timeout whatever the network says", () => {
    for (const net of ["connecting", "ready", "down"] as const) {
      expect(codeStep(net, CODE_SLOW_AFTER_MS)).toBe("slow");
    }
  });
  it("schedules the next change and stops after slow", () => {
    expect(nextCodeStepAt(0)).toBe(CODE_PUBLISHING_AFTER_MS);
    expect(nextCodeStepAt(CODE_PUBLISHING_AFTER_MS)).toBe(CODE_SLOW_AFTER_MS);
    expect(nextCodeStepAt(CODE_SLOW_AFTER_MS)).toBeNull();
  });
});
