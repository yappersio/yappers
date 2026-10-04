import { describe, expect, it } from "vitest";
import { createHomeReorderScope } from "./homeReorderScope";

describe("Home reorder view ownership", () => {
  it("captures no permission before activation or after retirement", () => {
    const scope = createHomeReorderScope();
    expect(scope.capture("a")).toBeNull();
    const first = scope.activate("a");
    expect(scope.capture("a")).toBe(first);
    expect(scope.capture("b")).toBeNull();
    scope.retire(first);
    expect(scope.capture("a")).toBeNull();
    expect(scope.isCurrent(first, "a")).toBe(false);
  });
  it("never revives A's original lease after A to B to A", () => {
    const scope = createHomeReorderScope();
    const firstA = scope.activate("a");
    scope.activate("b");
    const secondA = scope.activate("a");
    expect(secondA.epoch).toBeGreaterThan(firstA.epoch);
    expect(scope.isCurrent(firstA, "a")).toBe(false);
    expect(scope.isCurrent(secondA, "a")).toBe(true);
  });
  it("same-account reattachment and an older cleanup cannot retire the new owner", () => {
    const scope = createHomeReorderScope();
    const first = scope.activate("a");
    scope.retire(first);
    const resumed = scope.activate("a");
    scope.retire(first);
    expect(scope.isCurrent(first, "a")).toBe(false);
    expect(scope.isCurrent(resumed, "a")).toBe(true);
  });
  it("a response from a retired lease cannot authorize failure feedback or menu work", async () => {
    const scope = createHomeReorderScope();
    const first = scope.activate("a");
    let finish!: () => void;
    const pending = new Promise<void>((resolve) => { finish = resolve; });
    const response = pending.then(() => scope.isCurrent(first, "a"));
    scope.retire(first);
    const next = scope.activate("a");
    finish();
    expect(await response).toBe(false);
    expect(scope.isCurrent(next, "a")).toBe(true);
  });
});
