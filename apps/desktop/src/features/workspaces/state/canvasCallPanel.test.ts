import { afterEach, expect, it } from "vitest";

import {
  callLayout,
  canvasCallPanelSnapshot,
  hideCanvasCallPanel,
  setCanvasCallPanelActive,
  showCanvasCallPanel,
} from "./canvasCallPanel";

import { insertWindow, projectWorkspace } from "../model/tree";
import { MAX_WORKSPACE_WINDOWS, type Workspace } from "../model/types";

afterEach(() => setCanvasCallPanelActive(false));

it.each([[1200, 760], [400, 800]])("keeps the call clear of 1..N rooms on %i × %i", (width, height) => {
  const stage = { x: 0, y: 0, width, height };
  const { rooms, call } = callLayout(stage, 8, true);
  expect(call).not.toBeNull();
  let canvas: Workspace = { id: "canvas", name: "Canvas", windows: {}, root: null, floating: {},
    focusedId: null, gaps: true, mode: "dwindle" };
  for (let i = 0; i < MAX_WORKSPACE_WINDOWS; i++) {
    const id = String(i);
    canvas = insertWindow(canvas, { id, source: { kind: "dm", peerId: id } }, { bounds: rooms, gap: 8 });
    const projection = projectWorkspace(canvas, rooms, 8);
    expect(projection.visible.length).toBeGreaterThan(0);
    for (const rect of projection.rects.values()) {
      expect(rect.x + rect.width <= call!.x || rect.y + rect.height <= call!.y).toBe(true);
    }
  }
  expect(callLayout(stage, 8, false).rooms).toEqual(stage);
});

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
