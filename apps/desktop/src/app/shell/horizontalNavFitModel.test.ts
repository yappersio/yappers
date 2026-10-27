import { describe, expect, it } from "vitest";
import { HorizontalNavFitMemory, NAV_PRIORITY } from "./horizontalNavFitModel";

describe("horizontal navigation fit", () => {
  const items = NAV_PRIORITY.map(id => ({ id, width: 40 }));
  it("keeps everything that fits, then overflows settings, devices, spaces and workspaces one at a time", () => {
    const fit = new HorizontalNavFitMemory();
    expect(fit.measure(items, 348, 36, 4)).toEqual([]);
    for (let count = 1; count <= items.length; count++) {
      expect(fit.measure(items, 348 - count * 44 + 40, 36, 4)).toEqual(NAV_PRIORITY.slice(-count));
    }
  });
  it("uses actual label widths and only the look's visible destinations", () => {
    const fit = new HorizontalNavFitMemory();
    expect(fit.measure([{ id: "messages", width: 140 }, { id: "devices", width: 110 }], 254, 36, 4)).toEqual([]);
    expect(fit.measure([{ id: "messages", width: 140 }, { id: "devices", width: 110 }], 220, 36, 4)).toEqual(["devices"]);
  });
  it("restores badges' destinations in reverse order without oscillating at the boundary", () => {
    const fit = new HorizontalNavFitMemory();
    expect(fit.measure(items, 300, 36, 4)).toEqual(["devices", "settings"]);
    expect(fit.measure(items, 344, 36, 4)).toEqual(["devices", "settings"]);
    expect(fit.measure(items, 348, 36, 4)).toEqual(["settings"]);
    expect(fit.measure(items, 352, 36, 4)).toEqual([]);
    expect(fit.measure(items, 348, 36, 4)).toEqual([]);
  });
});
