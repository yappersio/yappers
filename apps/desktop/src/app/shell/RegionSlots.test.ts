// `readShellOptIns`/`sameOptIns` cover the shell root's own behavioural
// opt-ins (RegionSlots.tsx); this is the regression guard for THEME1's
// top-nav fix: Sky, Night, Lens and Pixel each fix their system-navigation
// item to a small icon-only box with no room for a label, so
// `--hub-sysnav-labels: icons` must turn off labels at every width -- not
// just the responsive default (1600 px) `readShellOptIns`/`metricsFor`
// otherwise apply -- or the shell breaks a route name across lines inside
// that fixed box instead of leaving it as an icon with a tooltip.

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

describe("readShellOptIns", () => {
  it("defaults to neither always nor never (the responsive 1600 px switch applies)", () => {
    const optIns = readShellOptIns(read({}));
    expect(optIns.labelsAlways).toBe(false);
    expect(optIns.labelsNever).toBe(false);
  });

  it("reads --hub-sysnav-labels: always (Relay's numbered tabs)", () => {
    const optIns = readShellOptIns(read({ "--hub-sysnav-labels": "always" }));
    expect(optIns.labelsAlways).toBe(true);
    expect(optIns.labelsNever).toBe(false);
  });

  it("reads --hub-sysnav-labels: icons (Sky's, Night's, Lens's and Pixel's fixed icon buttons)", () => {
    const optIns = readShellOptIns(read({ "--hub-sysnav-labels": "icons" }));
    expect(optIns.labelsAlways).toBe(false);
    expect(optIns.labelsNever).toBe(true);
  });

  it("treats an unrecognised value the same as unset", () => {
    const optIns = readShellOptIns(read({ "--hub-sysnav-labels": "sometimes" }));
    expect(optIns.labelsAlways).toBe(false);
    expect(optIns.labelsNever).toBe(false);
  });
});

describe("sameOptIns", () => {
  it("tells always and never apart from the default and from each other", () => {
    const responsive = DEFAULT_OPT_INS;
    const always = readShellOptIns(read({ "--hub-sysnav-labels": "always" }));
    const never = readShellOptIns(read({ "--hub-sysnav-labels": "icons" }));
    expect(sameOptIns(responsive, always)).toBe(false);
    expect(sameOptIns(responsive, never)).toBe(false);
    expect(sameOptIns(always, never)).toBe(false);
    expect(sameOptIns(never, readShellOptIns(read({ "--hub-sysnav-labels": "icons" })))).toBe(true);
  });
});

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

  it("follows the width an experience names: Horizon's dock has its labels from 1440 px", () => {
    const horizon = readShellOptIns(read({ "--hub-sysnav-labels-from": "1440" }));
    expect(isCompactNav(1439, horizon)).toBe(true);
    expect(isCompactNav(1440, horizon)).toBe(false);
    expect(isCompactNav(1599, horizon)).toBe(false);
    expect(isCompactNav(720, horizon)).toBe(true);
  });

  it("leaves always and never as they are, whatever width an experience names", () => {
    const always = readShellOptIns(read({ "--hub-sysnav-labels": "always", "--hub-sysnav-labels-from": "1440" }));
    const never = readShellOptIns(read({ "--hub-sysnav-labels": "icons", "--hub-sysnav-labels-from": "1440" }));
    for (const width of [720, 1440, 1920]) {
      expect(isCompactNav(width, always), `always at ${width}`).toBe(false);
      expect(isCompactNav(width, never), `never at ${width}`).toBe(true);
    }
  });
});
