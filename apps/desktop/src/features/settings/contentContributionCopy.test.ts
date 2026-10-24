import { describe, expect, it } from "vitest";

import type { ContentResourceSettings } from "../../bridge/backend";
import { settingsMessages as en } from "../../i18n/catalogs/en/settings";
import { settingsMessages as tr } from "../../i18n/catalogs/tr/settings";

const DECISIONS: ContentResourceSettings["decision"][] = [
  "allowed",
  "disabled",
  "paused",
  "bandwidth_limit",
  "network_constrained",
  "battery_constrained",
  "serve_concurrency_limit",
];

const SIGNALS: ContentResourceSettings["networkSignal"][] = ["allowed", "constrained", "unknown"];

// Test round 1, T38: the contribution settings copy tells the truth.
describe.each([
  ["en", en],
  ["tr", tr],
])("content contribution copy (%s)", (_locale, text) => {
  it("says what 0 means for every limit", () => {
    for (const detail of [
      text.contentLimitDetail,
      text.concurrentTransfersDetail,
      text.uploadRateDetail,
    ]) {
      expect(detail).toContain("0:");
    }
    expect(text.contributionBoundary).toContain("0");
  });

  it("names every resharing decision apart", () => {
    const names = DECISIONS.map((decision) => text.decision(decision));
    expect(new Set(names).size).toBe(DECISIONS.length);
    expect(names.every((name) => name.length > 0)).toBe(true);
  });

  it("words the network and battery signals apart", () => {
    for (const signal of SIGNALS) {
      expect(text.networkSignal(signal).length).toBeGreaterThan(0);
      expect(text.batterySignal(signal).length).toBeGreaterThan(0);
    }
    expect(text.networkSignal("constrained")).not.toBe(text.batterySignal("constrained"));
  });

  it("asks before saving lets go of copies, and says a released file needs someone online", () => {
    for (const line of [
      text.releaseCopiesTitle,
      text.releaseCopiesEstimate(4, "2 MB"),
      text.releaseCopiesConfirm,
      text.releaseCopiesChanged,
    ]) {
      expect(line.length).toBeGreaterThan(0);
    }
    // A released file is fetched again only from someone who has it.
    expect(text.releaseCopiesEstimate(4, "2 MB")).toMatch(/online|çevrimiçi/u);
  });

  it("names the cache sizes apart and says how much the cache uses", () => {
    expect(text.cacheSizeNone).not.toBe(text.cacheSizeUnlimited);
    expect(text.cacheSizeDetail("1.5 GB")).toContain("1.5 GB");
  });

  it("counts the user's own uploads", () => {
    expect(text.ownUsageValue("2 MB", 3)).toContain("2 MB");
    expect(text.ownUsageValue("2 MB", 3)).toContain("3");
  });
});

it("uses the singular for one own upload in English", () => {
  expect(en.ownUsageValue("1 MB", 1)).toBe("1 MB in 1 file");
  expect(en.ownUsageValue("1 MB", 2)).toBe("1 MB in 2 files");
});
