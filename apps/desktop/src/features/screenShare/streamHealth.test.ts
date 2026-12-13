import { describe, expect, it } from "vitest";

import { streamHealth, viewerCause } from "./streamHealth";

describe("stream health", () => {
  it("is good with nothing wrong, weak when quality or the picture lags, bad while reconnecting", () => {
    expect(streamHealth(null)).toBe("good");
    expect(streamHealth("path_pressure")).toBe("weak");
    expect(streamHealth("relay_budget")).toBe("weak");
    expect(streamHealth("catching_up")).toBe("weak");
    expect(streamHealth("reconnecting")).toBe("bad");
  });

  it("lets a lost link outrank a lagging picture", () => {
    expect(viewerCause(null, false)).toBeNull();
    expect(viewerCause(null, true)).toBe("catching_up");
    expect(viewerCause("reconnecting", true)).toBe("reconnecting");
  });
});
