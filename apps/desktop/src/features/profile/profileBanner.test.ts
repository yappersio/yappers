import { describe, expect, it } from "vitest";

import { defaultCatalogImage } from "../../shared/ui/art/catalogModel";
import { profileBannerChange, profileBannerImage, profileBannerPick } from "./profileBanner";

const ACCOUNT = "a".repeat(64);

describe("profileBannerImage", () => {
  it("shows the account's default catalog image without a banner or for a key this look cannot draw", () => {
    const fallback = defaultCatalogImage(ACCOUNT, "sky-light").id;
    for (const banner of [null, undefined, "", "no-such-backdrop", "Abstract-01", "scene-0"]) {
      expect(profileBannerImage(ACCOUNT, banner, "sky-light")).toBe(fallback);
    }
    // Regions are Horizon's own: another look shows the default.
    expect(profileBannerImage(ACCOUNT, "region-anatolia", "sky-light")).toBe(fallback);
    expect(profileBannerImage(ACCOUNT, "region-anatolia", "horizon-dark")).toBe("region-anatolia");
  });

  it("draws a catalog key this look has", () => {
    expect(profileBannerImage(ACCOUNT, "city-istanbul", "pixel-dark")).toBe("city-istanbul");
  });
});

describe("profileBannerPick and profileBannerChange", () => {
  const fallback = defaultCatalogImage(ACCOUNT, "night-dark").id;

  it("keeps no banner when the default image is picked again", () => {
    expect(profileBannerPick(null, fallback, ACCOUNT, "night-dark")).toBeNull();
    expect(profileBannerChange(null, null)).toEqual({ kind: "keep" });
  });

  it("keeps a saved banner when the image it shows is picked again", () => {
    expect(profileBannerPick("city-rome", "city-rome", ACCOUNT, "night-dark")).toBe("city-rome");
    expect(profileBannerChange("city-rome", "city-rome")).toEqual({ kind: "keep" });
    // A key this look cannot draw shows the default; picking that keeps the saved key.
    expect(profileBannerPick("region-europe", fallback, ACCOUNT, "night-dark")).toBe("region-europe");
  });

  it("sets any other picked image, the default one included once a banner is saved", () => {
    expect(profileBannerPick(null, "abstract-03", ACCOUNT, "night-dark")).toBe("abstract-03");
    expect(profileBannerChange(null, "abstract-03")).toEqual({ kind: "set", key: "abstract-03" });
    expect(profileBannerPick("city-rome", fallback, ACCOUNT, "night-dark")).toBe(fallback);
    expect(profileBannerChange("city-rome", fallback)).toEqual({ kind: "set", key: fallback });
  });
});
