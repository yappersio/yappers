import { afterEach, describe, expect, it } from "vitest";

import { scopedMemberPaging } from "../../features/scopedSpaces/scopedMemberPaging";
import { OTHER_SPACE, SPACE, memoryStorage } from "./notificationFixtures";
import {
  LARGE_SPACE_MEMBERS,
  createNotificationLevelsStore,
  parseNotificationLevels,
  setSpaceNotificationLevel,
  spaceNotificationLevel,
} from "./notificationLevels";
import { createNotificationPreferencesStore } from "./notificationPreferences";

function setup() {
  const memory = memoryStorage();
  return {
    memory,
    levels: createNotificationLevelsStore(() => memory.storage),
    preferences: createNotificationPreferencesStore(() => memory.storage),
  };
}

afterEach(() => {
  scopedMemberPaging.setState({ pages: {} });
});

describe("a Space's notification level", () => {
  it("defaults to Only mentions from a hundred members, and All messages below or unknown", () => {
    const { levels, preferences } = setup();
    const level = () => spaceNotificationLevel(preferences.getState().preferences, levels.getState(), SPACE);
    expect(level()).toBe("all");
    scopedMemberPaging.setState({ pages: { [SPACE]: { next: null, total: LARGE_SPACE_MEMBERS - 1, bots: 0 } } });
    expect(level()).toBe("all");
    scopedMemberPaging.setState({ pages: { [SPACE]: { next: null, total: LARGE_SPACE_MEMBERS, bots: 0 } } });
    expect(level()).toBe("mentions");
  });

  it("keeps a choice over the default; Nothing is the Space's mute", () => {
    const { memory, levels, preferences } = setup();
    scopedMemberPaging.setState({ pages: { [SPACE]: { next: null, total: 5_000, bots: 0 } } });
    const level = (spaceId: string) =>
      spaceNotificationLevel(preferences.getState().preferences, levels.getState(), spaceId);
    setSpaceNotificationLevel(SPACE, "all", levels, preferences, () => memory.storage);
    expect(level(SPACE)).toBe("all");
    setSpaceNotificationLevel(SPACE, "nothing", levels, preferences, () => memory.storage);
    expect(level(SPACE)).toBe("nothing");
    expect(preferences.getState().preferences.mutedSpaces).toEqual([SPACE]);
    setSpaceNotificationLevel(SPACE, "mentions", levels, preferences, () => memory.storage);
    expect(level(SPACE)).toBe("mentions");
    expect(preferences.getState().preferences.mutedSpaces).toEqual([]);
    expect(level(OTHER_SPACE)).toBe("all");
    // The choice persists for the next start.
    expect(createNotificationLevelsStore(() => memory.storage).getState().levels).toEqual({
      [SPACE]: "mentions",
    });
  });

  it("reads only the exact stored document", () => {
    expect(parseNotificationLevels({ version: 1, levels: { a: "all" } })).toEqual({
      version: 1,
      levels: { a: "all" },
    });
    for (const bad of [
      null,
      { version: 2, levels: {} },
      { version: 1, levels: { a: "nothing" } },
      { version: 1, levels: [], extra: true },
      { version: 1 },
    ]) {
      expect(parseNotificationLevels(bad)).toBeNull();
    }
  });
});
