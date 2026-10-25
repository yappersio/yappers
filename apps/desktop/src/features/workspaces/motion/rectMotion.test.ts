import { describe, expect, it } from "vitest";
import { rectMotionPlan } from "./rectMotion";

describe("Workspace material motion", () => {
  it("uses an unscaled maximum envelope for shrinking glass", () => {
    const plan = rectMotionPlan({ x: 10, y: 20, width: 600, height: 400 }, { x: 90, y: 80, width: 300, height: 700 }, "14px", true);
    expect(plan.width).toBe(600);
    expect(plan.height).toBe(700);
    expect(plan.from.clipPath).toBe("inset(0 0px 300px 0 round 14px)");
    expect(plan.to.clipPath).toBe("inset(0 300px 0px 0 round 14px)");
    expect(plan.from.transform).not.toContain("scale");
    expect(Object.keys(plan.from).sort()).toEqual(["clipPath", "transform"]);
  });
  it("starts growing content at its previous visible dimensions", () => {
    const plan = rectMotionPlan({ x: 0, y: 0, width: 300, height: 300 }, { x: 500, y: 100, width: 600, height: 400 }, "26px", false);
    expect(plan.width).toBe(600);
    expect(plan.from.transform).toBe("translate(0px, 0px) scale(0.5, 0.75)");
    expect(plan.to.transform).toBe("translate(500px, 100px) scale(1, 1)");
    expect(plan.from.clipPath).toBe(plan.to.clipPath);
  });
  it("animates both shrinking dimensions even when the position does not change", () => {
    const plan = rectMotionPlan({ x: 10, y: 20, width: 600, height: 400 }, { x: 10, y: 20, width: 300, height: 200 }, "14px", false);
    expect(plan.from.transform).toBe("translate(10px, 20px) scale(2, 2)");
    expect(plan.to.transform).toBe("translate(10px, 20px) scale(1, 1)");
    expect(plan.from).not.toEqual(plan.to);
  });
  it("handles simultaneous shrinking width and growing height", () => {
    const plan = rectMotionPlan({ x: 0, y: 0, width: 600, height: 400 }, { x: 0, y: 0, width: 300, height: 800 }, "14px", false);
    expect(plan.from.transform).toBe("translate(0px, 0px) scale(2, 0.5)");
    expect(plan.width).toBe(300);
    expect(plan.height).toBe(800);
    expect(Object.keys(plan.from).sort()).toEqual(["clipPath", "transform"]);
  });
});
