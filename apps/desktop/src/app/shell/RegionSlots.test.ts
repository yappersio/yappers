// `readShellOptIns`/`sameOptIns` cover the shell root's own behavioural opt-ins
// (RegionSlots.tsx); `isCompactNav` is the vertical rail's labels switch.

import { describe, expect, it } from "vitest";

import {
  DEFAULT_OPT_INS,
  SYSNAV_LABELS_FROM,
  isCompactNav,
  readShellOptIns,
  sameOptIns,
} from "./RegionSlots";

function read(values: Readonly<Record<string, string>>): (property: string) => string {
  return (property) => values[property] ?? "";
}

describe("--hub-sysnav-labels-from (the Horizon dock, test round 1)", () => {
  it("reads the width from which the labels show", () => {
    expect(readShellOptIns(read({ "--hub-sysnav-labels-from": "1440" })).labelsFrom).toBe(1440);
    expect(readShellOptIns(read({ "--hub-sysnav-labels-from": " 1280 " })).labelsFrom).toBe(1280);
  });

  it("is the shell's own width when the experience names none, or names nonsense", () => {
    expect(DEFAULT_OPT_INS.labelsFrom).toBeNull();
    for (const value of ["", "wide", "0", "-1440", "NaN"]) {
      expect(readShellOptIns(read({ "--hub-sysnav-labels-from": value })).labelsFrom, value).toBeNull();
    }
  });

  it("tells a look that names a width from one that does not", () => {
    const horizon = readShellOptIns(read({ "--hub-sysnav-labels-from": "1440" }));
    expect(sameOptIns(DEFAULT_OPT_INS, horizon)).toBe(false);
    expect(sameOptIns(horizon, readShellOptIns(read({ "--hub-sysnav-labels-from": "1440" })))).toBe(true);
    expect(sameOptIns(horizon, readShellOptIns(read({ "--hub-sysnav-labels-from": "1280" })))).toBe(false);
  });
});

describe("isCompactNav: icons with tooltips, or labels", () => {
  it("is icons below 1600 px and labels from it, by default", () => {
    expect(SYSNAV_LABELS_FROM).toBe(1600);
    expect(isCompactNav(1599, DEFAULT_OPT_INS)).toBe(true);
    expect(isCompactNav(1600, DEFAULT_OPT_INS)).toBe(false);
    expect(isCompactNav(1024, DEFAULT_OPT_INS)).toBe(true);
    expect(isCompactNav(2560, DEFAULT_OPT_INS)).toBe(false);
  });

  it("follows the width an experience names", () => {
    const horizon = readShellOptIns(read({ "--hub-sysnav-labels-from": "1440" }));
    expect(isCompactNav(1439, horizon)).toBe(true);
    expect(isCompactNav(1440, horizon)).toBe(false);
    expect(isCompactNav(1599, horizon)).toBe(false);
    expect(isCompactNav(720, horizon)).toBe(true);
  });

  it("keeps an icon-only experience icon-only at every width", () => {
    const icons = readShellOptIns(read({
      "--hub-sysnav-icons-only": "1",
      "--hub-sysnav-labels-from": "1440",
    }));
    expect(icons.iconsOnly).toBe(true);
    expect(isCompactNav(1440, icons)).toBe(true);
    expect(isCompactNav(2560, icons)).toBe(true);
    expect(sameOptIns(DEFAULT_OPT_INS, icons)).toBe(false);
  });
});
