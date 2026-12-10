import { describe, expect, it, vi } from "vitest";

import { needsVideoWrapper, youtubeRoute } from "./videoWrapper";

const MAC = "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15 (KHTML, like Gecko)";
const WINDOWS = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/130.0 Safari/537.36";
const LINUX = "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/605.1.15 (KHTML, like Gecko)";
const IPHONE = "Mozilla/5.0 (iPhone; CPU iPhone OS 18_0 like Mac OS X) AppleWebKit/605.1.15";

describe("how YouTube plays", () => {
  it("needs the wrapper only on Apple webviews", () => {
    expect(needsVideoWrapper(MAC)).toBe(true);
    expect(needsVideoWrapper(IPHONE)).toBe(true);
    expect(needsVideoWrapper(WINDOWS)).toBe(false);
    expect(needsVideoWrapper(LINUX)).toBe(false);
  });

  it("plays directly where the wrapper is not needed, without asking whether it is published", async () => {
    const asked = vi.fn(async () => false);
    expect(await youtubeRoute(false, asked)).toBe("direct");
    expect(asked).not.toHaveBeenCalled();
  });

  it("uses the wrapper where it is needed and published, else opens the browser", async () => {
    expect(await youtubeRoute(true, async () => true)).toBe("wrapper");
    expect(await youtubeRoute(true, async () => false)).toBe("browser");
  });
});
