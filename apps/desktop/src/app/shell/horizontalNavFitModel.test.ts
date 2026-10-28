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
  it("restores a destination as soon as its real width fits, including removal of More", () => {
    const fit = new HorizontalNavFitMemory();
    expect(fit.measure(items, 300, 36, 4)).toEqual(["devices", "settings"]);
    expect(fit.measure(items, 344, 36, 4)).toEqual(["settings"]);
    expect(fit.measure(items, 348, 36, 4)).toEqual([]);
    expect(fit.measure(items, 352, 36, 4)).toEqual([]);
    expect(fit.measure(items, 348, 36, 4)).toEqual([]);
  });
  it("uses spare room for a shorter destination when the next long label cannot fit", () => {
    const fit = new HorizontalNavFitMemory();
    const measured = [{ id: "home" as const, width: 106 }, { id: "devices" as const, width: 100 }, { id: "settings" as const, width: 38 }];
    expect(fit.measure(measured, 220, 34, 0)).toEqual(["devices"]);
    expect(fit.measure(measured, 240, 34, 0)).toEqual(["settings"]);
    expect(fit.measure(measured, 244, 34, 0)).toEqual([]);
  });
  it("fills an exact fractional budget without an estimated return buffer", () => {
    const fit = new HorizontalNavFitMemory();
    const measured = [{ id: "messages" as const, width: 103.90625 }, { id: "devices" as const, width: 99.359375 }, { id: "settings" as const, width: 38 }];
    expect(fit.measure(measured, 200, 34, 0)).toEqual(["devices"]);
    expect(fit.measure(measured, 237.265625, 34, 0)).toEqual(["settings"]);
    expect(fit.measure(measured, 241.265625, 34, 0)).toEqual([]);
  });
});
