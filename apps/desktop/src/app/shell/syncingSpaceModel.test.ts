import { describe, expect, it } from "vitest";

import {
  peekLeadFact,
  spaceStillSyncing,
  syncingSpaceDetails,
  syncingSpaceName,
  type SyncingSpaceText,
} from "./syncingSpaceModel";

const TEXT: SyncingSpaceText = {
  lastTried: (ago) => `Last tried ${ago}`,
  lastTriedNow: "Last tried just now",
  notTried: "Not tried yet",
  members: (count, formatted) => (count === 0 ? "No member known yet" : `${formatted} members`),
};
const NOW = 1_700_000_000_000;
const STATES = { connecting: "Syncing", noPeerReachable: "Waiting", unreachable: "Could not sync" };

describe("syncingSpaceModel", () => {
  it("names a Space by its backup's name, or the stand-in", () => {
    expect(syncingSpaceName({ name: "Sifir1" }, "Syncing Space")).toBe("Sifir1");
    expect(syncingSpaceName({ name: null }, "Syncing Space")).toBe("Syncing Space");
  });

  it("leads a peek with the state of a Space being fetched, else its channels", () => {
    const channels = (count: number) => `${count} channels`;
    expect(peekLeadFact({ syncing: "unreachable", channelCount: 0 }, channels, STATES)).toBe("Could not sync");
    expect(peekLeadFact({ syncing: null, channelCount: 4 }, channels, STATES)).toBe("4 channels");
  });

  it("keeps the status layout for a syncing entry and for an empty read that contradicts the summary", () => {
    const member = { isMember: true, channelCount: 3 };
    expect(spaceStillSyncing({ spaceId: "a".repeat(64) }, null, false)).toBe(true);
    expect(spaceStillSyncing(null, member, true)).toBe(true);
    expect(spaceStillSyncing(null, { isMember: true, channelCount: 0 }, true)).toBe(false);
    expect(spaceStillSyncing(null, member, false)).toBe(false);
    expect(spaceStillSyncing(null, { isMember: false, channelCount: 3 }, true)).toBe(false);
  });

  it("states the last attempt and the members only while no member is reached", () => {
    expect(syncingSpaceDetails({ state: "connecting", lastAttemptMs: NOW, knownMembers: 2 }, NOW, "en", TEXT))
      .toEqual([]);
    expect(syncingSpaceDetails({ state: "noPeerReachable", lastAttemptMs: NOW - 5 * 60_000, knownMembers: 2 },
      NOW, "en", TEXT)).toEqual(["Last tried 5 minutes ago", "2 members"]);
    expect(syncingSpaceDetails({ state: "unreachable", lastAttemptMs: null, knownMembers: 0 }, NOW, "en", TEXT))
      .toEqual(["Not tried yet", "No member known yet"]);
    expect(syncingSpaceDetails({ state: "noPeerReachable", lastAttemptMs: NOW + 9_000, knownMembers: 1 },
      NOW, "en", TEXT)[0]).toBe("Last tried just now");
  });
});
