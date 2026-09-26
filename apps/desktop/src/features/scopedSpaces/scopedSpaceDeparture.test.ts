import { describe, expect, it } from "vitest";

import type { ScopedSpaceSummary } from "../../bridge/scopedSpacesBridge";

import { checkScopedSpaceDeparture } from "./scopedSpaceDeparture";
import type { ScopedQueryEntry, ScopedQueryStatus } from "./scopedSpaceQueryStore";

const SPACE_ID = "a".repeat(64);
const OTHER_SPACE_ID = "b".repeat(64);

function space(spaceId: string, name: string): ScopedSpaceSummary {
  return {
    spaceId,
    name,
    ownerAccountId: null,
    isOwner: false,
    isMember: true,
    permissions: ["send_message", "view_channel"],
    isAdmin: false,
    channelCount: 0,
    avatar: null,
    archived: false,
  };
}

function list(
  spaces: ScopedSpaceSummary[],
  status: ScopedQueryStatus = "ready",
): ScopedQueryEntry {
  return { kind: "spaceList", status, spaces, syncing: [], requestGeneration: 1, errorCode: null };
}

describe("checkScopedSpaceDeparture", () => {
  it("remembers the open Space while a settled list shows it", () => {
    const check = checkScopedSpaceDeparture(list([space(SPACE_ID, "Design")]), SPACE_ID, null);
    expect(check).toEqual({ kind: "listed", space: { spaceId: SPACE_ID, name: "Design" } });
  });

  it("reports a departure once a settled list no longer shows the Space it showed", () => {
    const check = checkScopedSpaceDeparture(list([space(OTHER_SPACE_ID, "Other")]), SPACE_ID, {
      spaceId: SPACE_ID,
      name: "Design",
    });
    expect(check).toEqual({ kind: "departed", name: "Design" });
  });

  it("is no departure for a Space no settled list has shown", () => {
    expect(checkScopedSpaceDeparture(list([]), SPACE_ID, null)).toEqual({ kind: "unchanged" });
    expect(
      checkScopedSpaceDeparture(list([]), SPACE_ID, { spaceId: OTHER_SPACE_ID, name: "Other" }),
    ).toEqual({ kind: "unchanged" });
  });

  it.each(["loading", "refreshing", "error"] as const)(
    "decides nothing from a %s list",
    (status) => {
      const remembered = { spaceId: SPACE_ID, name: "Design" };
      expect(checkScopedSpaceDeparture(list([], status), SPACE_ID, remembered)).toEqual({
        kind: "unchanged",
      });
    },
  );

  it("decides nothing before the list is cached at all", () => {
    expect(
      checkScopedSpaceDeparture(null, SPACE_ID, { spaceId: SPACE_ID, name: "Design" }),
    ).toEqual({ kind: "unchanged" });
  });
});
