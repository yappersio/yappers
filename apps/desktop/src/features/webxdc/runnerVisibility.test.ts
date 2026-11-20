import { describe, expect, it } from "vitest";

import { viewMayShow, type ViewBox } from "./runnerVisibility";

const view: ViewBox = { left: 800, top: 100, right: 1200, bottom: 800 };
const elsewhere: ViewBox = { left: 10, top: 10, right: 100, bottom: 40 };
const onTop: ViewBox = { left: 900, top: 120, right: 1000, bottom: 150 };

describe("mini app view visibility", () => {
  it("shows with nothing over the app", () => {
    expect(viewMayShow({ view, layers: [], toasts: [] })).toBe(true);
  });

  it("stays hidden until the pane is measured", () => {
    expect(viewMayShow({ view: null, layers: [], toasts: [] })).toBe(false);
  });

  it("hides under any modal or menu wherever it sits", () => {
    for (const kind of ["dialog", "sheet", "menu", "context-menu", "popover", "select", "palette"] as const) {
      expect(viewMayShow({ view, layers: [{ kind, box: elsewhere }], toasts: [] })).toBe(false);
    }
  });

  it("hides under a tooltip, hover card or toast only where it overlaps the app", () => {
    expect(viewMayShow({ view, layers: [{ kind: "tooltip", box: elsewhere }], toasts: [] })).toBe(true);
    expect(viewMayShow({ view, layers: [{ kind: "hover-card", box: onTop }], toasts: [] })).toBe(false);
    expect(viewMayShow({ view, layers: [{ kind: "tooltip", box: null }], toasts: [] })).toBe(false);
    expect(viewMayShow({ view, layers: [], toasts: [elsewhere] })).toBe(true);
    expect(viewMayShow({ view, layers: [], toasts: [onTop] })).toBe(false);
  });
});
