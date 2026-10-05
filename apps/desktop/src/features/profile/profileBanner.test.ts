import { describe, expect, it } from "vitest";

import { profileBannerChange, profileBannerPickerValue, profileBannerPlace } from "./profileBanner";

const ACCOUNT = "a".repeat(64);
const DEFAULT = { kind: "generated", seed: ACCOUNT, variant: 0 } as const;

describe("profileBannerPlace", () => {
  it("shows the account's scene 0 without a banner or for a key this look cannot draw", () => {
    for (const banner of [null, undefined, "", "no-such-backdrop", "Abstract-01", "scene-4"]) {
      expect(profileBannerPlace(ACCOUNT, banner, "sky-light")).toEqual(DEFAULT);
    }
    // Regions are Horizon's own: another look shows the default.
    expect(profileBannerPlace(ACCOUNT, "region-anatolia", "sky-light")).toEqual(DEFAULT);
    expect(profileBannerPlace(ACCOUNT, "region-anatolia", "horizon-dark")).toEqual({
      kind: "catalog",
      id: "region-anatolia",
    });
  });

  it("draws a catalog key or one of the account's own scenes", () => {
    expect(profileBannerPlace(ACCOUNT, "city-istanbul", "pixel-dark")).toEqual({
      kind: "catalog",
      id: "city-istanbul",
    });
    expect(profileBannerPlace(ACCOUNT, "scene-2", "night-dark")).toEqual({
      kind: "generated",
      seed: ACCOUNT,
      variant: 2,
    });
  });
});

describe("profileBannerChange", () => {
  it("keeps an untouched banner, removes the default and sets a picked key", () => {
    expect(profileBannerPickerValue(null)).toBe("scene-0");
    expect(profileBannerChange(null, "scene-0")).toEqual({ kind: "keep" });
    expect(profileBannerChange("city-rome", "city-rome")).toEqual({ kind: "keep" });
    expect(profileBannerChange("city-rome", "scene-0")).toEqual({ kind: "remove" });
    expect(profileBannerChange(null, "abstract-03")).toEqual({ kind: "set", key: "abstract-03" });
    expect(profileBannerChange(null, "Not a key")).toEqual({ kind: "keep" });
  });
});
