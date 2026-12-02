import { describe, expect, it } from "vitest";

import {
  FIRST_SPACE_TEMPLATE_IDS,
  shouldPulseFriends,
  shouldPulseSpaces,
  shouldShowFirstSpaceWelcome,
  shouldStopFriendsPulse,
  shouldStopSpacesPulse,
} from "./firstRunModel";
import { BUILTIN_TEMPLATE_IDS } from "../../spaceTemplates/builtinSpaceTemplates";

describe("the first-Space welcome", () => {
  const home = { onHome: true, listReady: true, spaceCount: 0, dismissed: false };

  it("opens on Home only after the list settles with no Space", () => {
    expect(shouldShowFirstSpaceWelcome(home)).toBe(true);
    expect(shouldShowFirstSpaceWelcome({ ...home, onHome: false })).toBe(false);
    expect(shouldShowFirstSpaceWelcome({ ...home, listReady: false })).toBe(false);
    expect(shouldShowFirstSpaceWelcome({ ...home, spaceCount: 1 })).toBe(false);
    expect(shouldShowFirstSpaceWelcome({ ...home, dismissed: true })).toBe(false);
  });

  it("treats a syncing Space as one the account has", () => {
    expect(shouldShowFirstSpaceWelcome({ ...home, spaceCount: 1 })).toBe(false);
  });
});

describe("the two dock hints", () => {
  it("pulses the create-Space tile only with a settled, empty list", () => {
    expect(shouldPulseSpaces({ listReady: true, spaceCount: 0, stopped: false })).toBe(true);
    expect(shouldPulseSpaces({ listReady: false, spaceCount: 0, stopped: false })).toBe(false);
    expect(shouldPulseSpaces({ listReady: true, spaceCount: 1, stopped: false })).toBe(false);
    expect(shouldPulseSpaces({ listReady: true, spaceCount: 0, stopped: true })).toBe(false);
  });

  it("pulses the People entry only with no accepted friend", () => {
    expect(shouldPulseFriends({ friendCount: 0, stopped: false })).toBe(true);
    expect(shouldPulseFriends({ friendCount: 1, stopped: false })).toBe(false);
    expect(shouldPulseFriends({ friendCount: 0, stopped: true })).toBe(false);
  });

  it("stops each hint for good when its condition becomes false", () => {
    expect(shouldStopSpacesPulse({ listReady: true, spaceCount: 0 })).toBe(false);
    expect(shouldStopSpacesPulse({ listReady: false, spaceCount: 1 })).toBe(false);
    expect(shouldStopSpacesPulse({ listReady: true, spaceCount: 1 })).toBe(true);
    expect(shouldStopFriendsPulse({ friendCount: 0 })).toBe(false);
    expect(shouldStopFriendsPulse({ friendCount: 1 })).toBe(true);
  });
});

describe("starter template list", () => {
  it("offers the eight templates in the window's order", () => {
    expect(FIRST_SPACE_TEMPLATE_IDS).toEqual([
      "gaming", "friends", "study", "community", "creators", "school", "local", "fantasy-rpg",
    ]);
  });

  it("matches the bundled template ids", () => {
    expect(FIRST_SPACE_TEMPLATE_IDS).toEqual(BUILTIN_TEMPLATE_IDS);
  });
});
