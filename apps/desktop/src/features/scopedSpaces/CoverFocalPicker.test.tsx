import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";

import { byRole } from "../../test/markup";

import { CoverFocalPicker, FINE_STEP, FOCAL_STEP, focalAfterKey, focalFromPoint } from "./CoverFocalPicker";

describe("focalFromPoint", () => {
  const box = { left: 100, top: 50, width: 400, height: 100 };

  it("maps a click to whole percents of the frame", () => {
    expect(focalFromPoint(box, 300, 100)).toEqual({ x: 50, y: 50 });
    expect(focalFromPoint(box, 100, 50)).toEqual({ x: 0, y: 0 });
    expect(focalFromPoint(box, 500, 150)).toEqual({ x: 100, y: 100 });
  });

  it("clamps a drag that leaves the frame", () => {
    expect(focalFromPoint(box, -50, 900)).toEqual({ x: 0, y: 100 });
    expect(focalFromPoint(box, 9000, -20)).toEqual({ x: 100, y: 0 });
  });

  it("answers nothing for a frame with no area", () => {
    expect(focalFromPoint({ left: 0, top: 0, width: 0, height: 10 }, 1, 1)).toBeNull();
  });
});

describe("focalAfterKey", () => {
  const at = { x: 50, y: 50 };

  it("moves by 5 percent per arrow key", () => {
    expect(focalAfterKey(at, "ArrowLeft", false)).toEqual({ x: 50 - FOCAL_STEP, y: 50 });
    expect(focalAfterKey(at, "ArrowRight", false)).toEqual({ x: 50 + FOCAL_STEP, y: 50 });
    expect(focalAfterKey(at, "ArrowUp", false)).toEqual({ x: 50, y: 50 - FOCAL_STEP });
    expect(focalAfterKey(at, "ArrowDown", false)).toEqual({ x: 50, y: 50 + FOCAL_STEP });
  });

  it("moves by 1 percent with Shift", () => {
    expect(focalAfterKey(at, "ArrowRight", true)).toEqual({ x: 50 + FINE_STEP, y: 50 });
    expect(focalAfterKey(at, "ArrowUp", true)).toEqual({ x: 50, y: 50 - FINE_STEP });
  });

  it("stops at 0 and 100", () => {
    expect(focalAfterKey({ x: 2, y: 98 }, "ArrowLeft", false)).toEqual({ x: 0, y: 98 });
    expect(focalAfterKey({ x: 98, y: 98 }, "ArrowDown", false)).toEqual({ x: 98, y: 100 });
  });

  it("ignores every other key", () => {
    expect(focalAfterKey(at, "Enter", false)).toBeNull();
    expect(focalAfterKey(at, "a", true)).toBeNull();
  });
});

describe("CoverFocalPicker", () => {
  function picker(disabled = false) {
    return renderToStaticMarkup(
      <CoverFocalPicker imageUrl="blob:cover" aspectRatio={4} focal={{ x: 30, y: 70 }} label="Focal point"
        valueText="Horizontal 30%, vertical 70%" help="Use the arrow keys." disabled={disabled} onChange={() => {}} />,
    );
  }

  it("is one focusable control that names its value", () => {
    const html = picker();
    const slider = byRole(html, "slider", "Focal point");
    expect(slider).not.toBeNull();
    expect(slider?.attrs.tabindex).toBe("0");
    expect(slider?.attrs["aria-valuetext"]).toBe("Horizontal 30%, vertical 70%");
    expect(slider?.attrs["aria-describedby"]).toBeTruthy();
    expect(html).toContain("left:30%;top:70%");
  });

  it("leaves the tab order while disabled", () => {
    const slider = byRole(picker(true), "slider", "Focal point");
    expect(slider?.attrs.tabindex).toBe("-1");
    expect(slider?.attrs["aria-disabled"]).toBe("true");
  });
});
