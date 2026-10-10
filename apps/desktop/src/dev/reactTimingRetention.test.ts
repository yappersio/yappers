import { describe, expect, it, vi } from "vitest";
import { REACT_TIMING_LIMIT, trimReactTimings } from "./reactTimingRetention";

const component = (name = "render") => ({ name, detail: { devtools: { track: "Components ⚛" } } });

describe("preview React timing retention", () => {
  it("keeps a bounded diagnostic window without clearing application entries", () => {
    const clear = vi.fn();
    trimReactTimings([...Array.from({ length: REACT_TIMING_LIMIT }, () => component()),
      { name: "app transition" }, { name: "other", detail: { devtools: { track: "app" } } }], clear);
    expect(clear).not.toHaveBeenCalled();
  });

  it("clears overflowing component and scheduler names once, preserving other measures", () => {
    const clear = vi.fn();
    trimReactTimings([...Array.from({ length: REACT_TIMING_LIMIT }, () => component()),
      component("effect"), { name: "commit", detail: { devtools: { trackGroup: "Scheduler ⚛" } } },
      { name: "app transition" }], clear);
    expect(clear.mock.calls).toEqual([["render"], ["effect"], ["commit"]]);
  });

  it("bounds repeated batches without keeping component detail objects", () => {
    const clear = vi.fn();
    for (let batch = 0; batch < 3; batch++) {
      trimReactTimings(Array.from({ length: REACT_TIMING_LIMIT + 1 }, () => component()), clear);
      trimReactTimings([], clear);
    }
    expect(clear.mock.calls).toEqual([["render"], ["render"], ["render"]]);
  });
});
