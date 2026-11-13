import { describe, expect, it } from "vitest";

import { seededCatalogImage } from "../../shared/ui/art/catalogModel";
import { profileBannerChange, profileBannerImage, profileBannerPick } from "./profileBanner";

const ACCOUNT = "a".repeat(64);

describe("profileBannerImage", () => {
  it("shows the account's default image from the look's own set without a banner or for an unknown key", () => {
    const fallback = seededCatalogImage(ACCOUNT, "sky-light");
    expect(fallback.startsWith("sky-")).toBe(true);
    for (const banner of [null, undefined, "", "no-such-backdrop", "Abstract-01", "scene-0", "city-istanbul"]) {
      expect(profileBannerImage(ACCOUNT, banner, "sky-light")).toBe(fallback);
    }
  });

  it("draws any catalog key in any look", () => {
    expect(profileBannerImage(ACCOUNT, "horizon-region-anatolia", "sky-light")).toBe("horizon-region-anatolia");
    expect(profileBannerImage(ACCOUNT, "night-istanbul", "pixel-dark")).toBe("night-istanbul");
  });

  it("gives a Terminal profile a real picture instead of the set's single black image", () => {
    const image = profileBannerImage(ACCOUNT, null, "terminal-dark");
    expect(image).not.toBe("terminal-abstract-01");
    expect(image.startsWith("generative-")).toBe(true);
    // A chosen black banner is still the person's own choice.
    expect(profileBannerImage(ACCOUNT, "terminal-abstract-01", "terminal-dark"))
      .toBe("terminal-abstract-01");
  });

  it("picks every account its own default in every look", () => {
    const looks = [
      "sky-light", "sky-dark", "night-dark", "lens-light", "lens-dark",
      "horizon-dark", "pixel-light", "pixel-dark", "relay-dark", "terminal-dark",
    ] as const;
    for (const look of looks) {
      expect(profileBannerImage("a".repeat(64), null, look))
        .not.toBe(profileBannerImage("b".repeat(64), null, look));
    }
  });
});

describe("profileBannerPick and profileBannerChange", () => {
  const fallback = seededCatalogImage(ACCOUNT, "night-dark");

  it("keeps no banner when the default image is picked again", () => {
    expect(profileBannerPick(null, fallback, ACCOUNT, "night-dark")).toBeNull();
    expect(profileBannerChange(null, null)).toEqual({ kind: "keep" });
  });

  it("keeps a saved banner when the image it shows is picked again", () => {
    expect(profileBannerPick("sky-rome", "sky-rome", ACCOUNT, "night-dark")).toBe("sky-rome");
    expect(profileBannerChange("sky-rome", "sky-rome")).toEqual({ kind: "keep" });
    // A retired key shows the default; picking that keeps the saved key.
    expect(profileBannerPick("city-rome", fallback, ACCOUNT, "night-dark")).toBe("city-rome");
  });

  it("sets any other picked image, the default one included once a banner is saved", () => {
    expect(profileBannerPick(null, "relay-abstract-03", ACCOUNT, "night-dark")).toBe("relay-abstract-03");
    expect(profileBannerChange(null, "relay-abstract-03")).toEqual({ kind: "set", key: "relay-abstract-03" });
    expect(profileBannerPick("sky-rome", fallback, ACCOUNT, "night-dark")).toBe(fallback);
    expect(profileBannerChange("sky-rome", fallback)).toEqual({ kind: "set", key: fallback });
  });
});
