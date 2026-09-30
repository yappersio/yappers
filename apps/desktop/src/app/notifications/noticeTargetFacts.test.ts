import { describe, expect, it } from "vitest";

import {
  SCOPED_SPACE_LIST_KEY,
  scopedChannelsKey,
} from "../../features/scopedSpaces/scopedSpaceQueryRuntime";
import {
  createScopedSpaceQueryStore,
  type ScopedQueryStatus,
} from "../../features/scopedSpaces/scopedSpaceQueryStore";
import { createCanonicalStore } from "../../state/canonical/canonicalStore";
import { readNoticeTargetFacts } from "./noticeTargetFacts";
import { createHarness } from "./notificationHarness";
import {
  ALICE,
  BOB,
  GENERAL,
  ME,
  OTHER_SPACE,
  SPACE,
  channelSummary,
  contact,
  spaceSummary,
} from "./notificationFixtures";

function stores(harness: ReturnType<typeof createHarness>) {
  return { canonical: harness.canonical, queryStore: harness.queryStore };
}

/** Puts the Space list and one Space's channels in a store, both with this status. */
function listed(status: ScopedQueryStatus) {
  const queryStore = createScopedSpaceQueryStore();
  queryStore.getState().replace(SCOPED_SPACE_LIST_KEY, {
    kind: "spaceList",
    status,
    spaces: [spaceSummary()],
    syncing: [],
    requestGeneration: 1,
    errorCode: null,
  });
  queryStore.getState().replace(scopedChannelsKey(SPACE), {
    kind: "channels",
    spaceId: SPACE,
    status,
    channels: [channelSummary({ channelId: GENERAL })],
    categories: [],
    requestGeneration: 2,
    errorCode: null,
  });
  return { canonical: createCanonicalStore(), queryStore };
}

describe("what the device knows when a notification is clicked", () => {
  it("is the contacts, the Spaces and the channels the stores hold", () => {
    const harness = createHarness({ contacts: [contact({ accountId: ALICE })] });
    const facts = readNoticeTargetFacts(stores(harness), ME, false);
    expect(facts.locked).toBe(false);
    expect(facts.contacts.map((entry) => entry.accountId)).toEqual([ALICE]);
    expect(facts.spaces?.map((space) => space.spaceId)).toEqual([SPACE]);
    expect(facts.channelsOf(SPACE)?.map((channel) => channel.channelId)).toContain(GENERAL);
  });

  it("carries the lock it is given", () => {
    const harness = createHarness();
    expect(readNoticeTargetFacts(stores(harness), ME, true).locked).toBe(true);
  });

  it("holds no contacts of another account than the one signed in", () => {
    const harness = createHarness({ contacts: [contact({ accountId: ALICE })] });
    expect(readNoticeTargetFacts(stores(harness), BOB, false).contacts).toEqual([]);
  });

  it("follows the stores: the next click sees the next list", () => {
    const harness = createHarness();
    harness.setSpaces([]);
    harness.acceptContacts([contact({ accountId: BOB })]);
    const facts = readNoticeTargetFacts(stores(harness), ME, false);
    expect(facts.spaces).toEqual([]);
    expect(facts.contacts.map((entry) => entry.accountId)).toEqual([BOB]);
  });

  it("does not know a Space's channels before that Space's list loaded", () => {
    const harness = createHarness();
    expect(readNoticeTargetFacts(stores(harness), ME, false).channelsOf(OTHER_SPACE)).toBeNull();
  });

  it("knows nothing of the Spaces before any list loaded", () => {
    const facts = readNoticeTargetFacts(
      { canonical: createCanonicalStore(), queryStore: createScopedSpaceQueryStore() },
      ME,
      false,
    );
    expect(facts.spaces).toBeNull();
    expect(facts.channelsOf(SPACE)).toBeNull();
    expect(facts.contacts).toEqual([]);
  });

  it.each(["ready", "refreshing"] as const)("knows the lists that are %s", (status) => {
    const facts = readNoticeTargetFacts(listed(status), ME, false);
    expect(facts.spaces?.map((space) => space.spaceId)).toEqual([SPACE]);
    expect(facts.channelsOf(SPACE)?.map((channel) => channel.channelId)).toEqual([GENERAL]);
  });

  it.each(["idle", "loading", "error"] as const)(
    "does not take the lists that are %s for the truth",
    (status) => {
      const facts = readNoticeTargetFacts(listed(status), ME, false);
      expect(facts.spaces).toBeNull();
      expect(facts.channelsOf(SPACE)).toBeNull();
    },
  );
});
