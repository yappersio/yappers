import { describe, expect, it } from "vitest";

import { enCatalog } from "../../../i18n/catalogs/en";

import {
  FIRST_SPACE_TEMPLATES,
  firstSpaceChannels,
  firstSpaceTemplateOf,
  shouldPulseFriends,
  shouldPulseSpaces,
  shouldShowFirstSpaceWelcome,
  shouldStopFriendsPulse,
  shouldStopSpacesPulse,
} from "./firstRunModel";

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

describe("starter templates", () => {
  it("offers the five templates in the window's order", () => {
    expect(FIRST_SPACE_TEMPLATES.map((template) => template.id)).toEqual([
      "gaming", "friends", "study", "community", "creators",
    ]);
  });

  it("maps Gaming to its text and voice channels", () => {
    const gaming = firstSpaceTemplateOf("gaming");
    expect(gaming).not.toBeNull();
    expect(firstSpaceChannels(gaming!, enCatalog).map((channel) => [channel.name, channel.kind])).toEqual([
      ["general", "text"],
      ["clips", "text"],
      ["looking-for-group", "text"],
      ["Lobby", "voice"],
      ["Squad", "voice"],
    ]);
  });

  it("maps Friends and Study group to their channels", () => {
    expect(firstSpaceChannels(firstSpaceTemplateOf("friends")!, enCatalog).map((channel) => channel.name))
      .toEqual(["general", "memes", "plans", "Hangout"]);
    expect(firstSpaceChannels(firstSpaceTemplateOf("study")!, enCatalog).map((channel) => channel.name))
      .toEqual(["general", "resources", "homework-help", "Study room"]);
  });

  it("makes Community's welcome read-only for members", () => {
    const channels = firstSpaceChannels(firstSpaceTemplateOf("community")!, enCatalog);
    expect(channels.map((channel) => [channel.name, channel.kind])).toEqual([
      ["welcome", "announcement"],
      ["general", "text"],
      ["announcements", "text"],
      ["off-topic", "text"],
      ["Voice", "voice"],
    ]);
  });

  it("maps Creators to its channels and rejects an unknown template", () => {
    expect(firstSpaceChannels(firstSpaceTemplateOf("creators")!, enCatalog).map((channel) => channel.name))
      .toEqual(["general", "showcase", "feedback", "Stage"]);
    expect(firstSpaceTemplateOf("unknown")).toBeNull();
  });
});
