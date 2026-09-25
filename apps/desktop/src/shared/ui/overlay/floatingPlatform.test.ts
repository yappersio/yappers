import { describe, expect, it } from "vitest";

import { parseZoom, scalePoint, scaleRect } from "./floatingPlatform";
import { transformOrigin } from "./useHubFloating";

describe("root-zoom-aware floating platform", () => {
  it("parses the computed zoom and falls back to 1", () => {
    expect(parseZoom("2")).toBe(2);
    expect(parseZoom("1.25")).toBe(1.25);
    expect(parseZoom("")).toBe(1);
    expect(parseZoom("normal")).toBe(1);
    expect(parseZoom("0")).toBe(1);
    expect(parseZoom(undefined)).toBe(1);
  });

  it("converts rectangles and points into zoomed CSS pixels", () => {
    const rect = { x: 200, y: 100, width: 80, height: 40 };
    expect(scaleRect(rect, 1)).toBe(rect);
    expect(scaleRect(rect, 2)).toEqual({ x: 100, y: 50, width: 40, height: 20 });
    expect(scalePoint({ x: 30, y: 60 }, 1.5)).toEqual({ x: 20, y: 40 });
  });

  it("grows each surface out of its anchor", () => {
    expect(transformOrigin("bottom", "start")).toBe("0% 0%");
    expect(transformOrigin("bottom", "end")).toBe("100% 0%");
    expect(transformOrigin("top", "center")).toBe("50% 100%");
    expect(transformOrigin("right", "start")).toBe("0% 0%");
    expect(transformOrigin("left", "end")).toBe("100% 100%");
  });
});
