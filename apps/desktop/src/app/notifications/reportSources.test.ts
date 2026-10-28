import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { privateReportFacts } from "../../bridge/reportingBridge";
import type { AppInvalidatedEvent } from "../../bridge/stateEvents";
import { scopedSpaceQueryStore } from "../../features/scopedSpaces/scopedSpaceQueryStore";
import { SCOPED_SPACE_LIST_KEY } from "../../features/scopedSpaces/scopedSpaceQueryRuntime";
import { createReportSources } from "./reportSources";
import type { InboxSourceContext } from "./inboxSourceContext";
vi.mock("../../bridge/reportingBridge", () => ({ privateReportFacts: vi.fn() }));
vi.mock("../../features/groups/groupData", () => ({ groupDataSnapshot: () => ({ groups: [] }) }));
const original = scopedSpaceQueryStore.getState().entries;
beforeEach(() => {
  vi.mocked(privateReportFacts).mockImplementation(async (accountId, spaceId) => ({
    accountId,
    spaceId,
    rows: [],
    nextCursor: null,
  }));
  scopedSpaceQueryStore.setState({
    entries: {
      [SCOPED_SPACE_LIST_KEY]: {
        kind: "spaceList",
        status: "ready",
        spaces: ["a", "b"].map((spaceId) => ({
          spaceId,
          isMember: true,
          archived: false,
          permissions: ["ban"],
        })),
      },
    },
  } as never);
});
afterEach(() => {
  scopedSpaceQueryStore.setState({ entries: original });
  vi.clearAllMocks();
});
function source() {
  const context: InboxSourceContext = {
    accountId: "account",
    startedAt: 0,
    active: () => true,
    changed: new WeakSet(),
    schedule: vi.fn(),
    emit: vi.fn(),
    allowed: () => false,
    spaceName: (id) => id,
  };
  return createReportSources(context);
}
const event = (kind: "space" | "spaceReports" | "spaceChannel", spaceId: string): AppInvalidatedEvent => ({
  revision: 1,
  sessionId: 1,
  accountId: "account",
  full: false,
  fullCause: null,
  scopes: [kind !== "spaceChannel" ? { kind, spaceId } : { kind, spaceId, channelId: "channel" }],
});
it("refreshes only the dirty Space and ignores message-channel invalidations", async () => {
  const reports = source();
  reports.read(0);
  await vi.waitFor(() => expect(privateReportFacts).toHaveBeenCalledTimes(2));
  vi.mocked(privateReportFacts).mockClear();
  reports.invalidate(event("spaceChannel", "a"));
  reports.read(1000);
  await Promise.resolve();
  expect(privateReportFacts).not.toHaveBeenCalled();
  reports.invalidate({ ...event("space", "a"), scopes: [{ kind: "spaceList" }] });
  reports.read(1500);
  await Promise.resolve();
  expect(privateReportFacts).not.toHaveBeenCalled();
  reports.invalidate(event("space", "a"));
  reports.read(1800);
  await Promise.resolve();
  expect(privateReportFacts).not.toHaveBeenCalled();
  reports.invalidate(event("spaceReports", "a"));
  reports.read(2000);
  await vi.waitFor(() => expect(privateReportFacts).toHaveBeenCalledTimes(1));
  expect(privateReportFacts).toHaveBeenLastCalledWith("account", "a", null);
  reports.read(61000);
  await vi.waitFor(() => expect(privateReportFacts).toHaveBeenCalledTimes(2));
  expect(privateReportFacts).toHaveBeenLastCalledWith("account", "b", null);
});
