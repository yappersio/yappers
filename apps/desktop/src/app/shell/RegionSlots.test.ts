// `readShellOptIns`/`sameOptIns` cover the shell root's own behavioural
// opt-ins (RegionSlots.tsx); this is the regression guard for THEME1's
// top-nav fix: Sky, Night, Lens and Pixel each fix their system-navigation
// item to a small icon-only box with no room for a label, so
// `--hub-sysnav-labels: icons` must turn off labels at every width -- not
// just the responsive default (1600 px) `readShellOptIns`/`metricsFor`
// otherwise apply -- or the shell breaks a route name across lines inside
// that fixed box instead of leaving it as an icon with a tooltip.

import { describe, expect, it } from "vitest";

import { DEFAULT_OPT_INS, readShellOptIns, sameOptIns } from "./RegionSlots";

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
