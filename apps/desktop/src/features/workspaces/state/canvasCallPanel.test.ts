import { afterEach, expect, it } from "vitest";

import {
  canvasCallPanelSnapshot,
  hideCanvasCallPanel,
  setCanvasCallPanelActive,
  showCanvasCallPanel,
} from "./canvasCallPanel";

afterEach(() => setCanvasCallPanelActive(false));

it("shows only while a desktop Canvas owns the panel", () => {
  expect(showCanvasCallPanel()).toBe(false);
  setCanvasCallPanelActive(true);
  expect(showCanvasCallPanel()).toBe(true);
});

it("hides the picture and keeps the call, then reopens", () => {
  setCanvasCallPanelActive(true);
  hideCanvasCallPanel();
  expect(canvasCallPanelSnapshot()).toEqual({ active: true, hidden: true });
  expect(showCanvasCallPanel()).toBe(true);
  expect(canvasCallPanelSnapshot()).toEqual({ active: true, hidden: false });
});

it("resets the close when the Canvas closes", () => {
  setCanvasCallPanelActive(true);
  hideCanvasCallPanel();
  setCanvasCallPanelActive(false);
  expect(canvasCallPanelSnapshot()).toEqual({ active: false, hidden: false });
});
