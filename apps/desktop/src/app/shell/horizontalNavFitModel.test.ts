import { describe, expect, it } from "vitest";
import { fitNav, NAV_PRIORITY, type NavMeasurement } from "./horizontalNavFitModel";

describe("horizontal navigation fit", () => {
  const items = NAV_PRIORITY.map(id => ({ id, width: 40 }));
  it("overflows lowest-priority destinations one at a time", () => {
    expect(fitNav(items, 348, 36, 4)).toEqual([]);
    for (let count = 1; count <= items.length; count++) {
      expect(fitNav(items, 348 - count * 44 + 40, 36, 4)).toEqual(NAV_PRIORITY.slice(-count));
    }
  });
  it("uses actual label widths and only the look's visible destinations", () => {
    const measured: NavMeasurement[] = [
      { id: "messages", width: 140 }, { id: "devices", width: 110 },
    ];
    expect(fitNav(measured, 254, 36, 4)).toEqual([]);
    expect(fitNav(measured, 220, 36, 4)).toEqual(["devices"]);
  });
  it("restores a destination as soon as its real width fits, including removal of More", () => {
    expect(fitNav(items, 300, 36, 4)).toEqual(["devices", "settings"]);
    expect(fitNav(items, 344, 36, 4)).toEqual(["settings"]);
    expect(fitNav(items, 348, 36, 4)).toEqual([]);
    expect(fitNav(items, 352, 36, 4)).toEqual([]);
    expect(fitNav(items, 348, 36, 4)).toEqual([]);
  });
  it("uses spare room for a shorter destination when the next long label cannot fit", () => {
    const measured: NavMeasurement[] = [
      { id: "home", width: 106 },
      { id: "devices", width: 100 },
      { id: "settings", width: 38 },
    ];
    expect(fitNav(measured, 220, 34, 0)).toEqual(["devices"]);
    expect(fitNav(measured, 240, 34, 0)).toEqual(["settings"]);
    expect(fitNav(measured, 244, 34, 0)).toEqual([]);
  });
  it("fills an exact fractional budget without an estimated return buffer", () => {
    const measured: NavMeasurement[] = [
      { id: "messages", width: 103.90625 },
      { id: "devices", width: 99.359375 },
      { id: "settings", width: 38 },
    ];
    expect(fitNav(measured, 200, 34, 0)).toEqual(["devices"]);
    expect(fitNav(measured, 237.265625, 34, 0)).toEqual(["settings"]);
    expect(fitNav(measured, 241.265625, 34, 0)).toEqual([]);
  });
});
