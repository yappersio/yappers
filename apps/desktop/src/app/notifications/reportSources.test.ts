import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { privateReportFacts } from "../../bridge/reportingBridge";
import type { AppInvalidatedEvent } from "../../bridge/stateEvents";
import { scopedSpaceQueryStore } from "../../features/scopedSpaces/scopedSpaceQueryStore";
import { SCOPED_SPACE_LIST_KEY } from "../../features/scopedSpaces/scopedSpaceQueryRuntime";
import { inboxStore } from "./inboxStore";
import { ingestInbox, reconcileInbox, resolveInboxItem } from "./inboxModel";
import { createReportSources } from "./reportSources";
import type { InboxSourceContext } from "./inboxSourceContext";
vi.mock("../../bridge/reportingBridge", () => ({ privateReportFacts: vi.fn() }));
vi.mock("../../features/groups/groupData", () => ({ groupDataSnapshot: () => ({ groups: [] }) }));
const original = scopedSpaceQueryStore.getState();
const originalInbox = inboxStore.getState();
beforeEach(() => {
  vi.mocked(privateReportFacts).mockImplementation(async (accountId, spaceId) => ({
    accountId,
    spaceId,
    rows: [],
    nextCursor: null,
  }));
  scopedSpaceQueryStore.setState({
    accountId: "account",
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
  scopedSpaceQueryStore.setState(original);
  inboxStore.setState(originalInbox);
  vi.clearAllMocks();
});
function source(overrides: Partial<InboxSourceContext> = {}) {
  const context: InboxSourceContext = {
    accountId: "account",
    startedAt: 0,
    active: () => true,
    changed: new WeakSet(),
    schedule: vi.fn(),
    emit: vi.fn(),
    allowed: () => false,
    spaceName: (id) => id,
    ...overrides,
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

it("prunes Space bookkeeping and releases the account lifetime", async () => {
  const show = (
    spaces: {
      spaceId: string;
      isMember?: boolean;
      archived?: boolean;
      permissions?: string[];
    }[],
  ) => scopedSpaceQueryStore.setState({
    accountId: "account",
    entries: {
      [SCOPED_SPACE_LIST_KEY]: {
        kind: "spaceList",
        status: "ready",
        spaces: spaces.map((space) => ({
          isMember: true, archived: false, permissions: ["ban"], ...space,
        })),
      },
    },
  } as never);
  const ids = ["a", "b", "c", "d"];
  const all = ids.map((spaceId) => ({ spaceId }));
  show(all);
  vi.mocked(privateReportFacts).mockImplementation(async (accountId, spaceId) => ({
    accountId, spaceId, nextCursor: null,
    rows: [{ reportId: "r", state: 0, createdAtMs: 0 }],
  }));
  const emit = vi.fn();
  const reports = source({ emit, allowed: () => true });
  const pending = (space: string) => ingestInbox([], {
    id: `report:${space}:r`, kind: "reportReceived", at: 0, actor: "", context: "", ext: {},
    source: { type: "report", space, report: "r" },
  }, 0)[0];
  const b = pending("b");
  inboxStore.setState({
    accountId: "account", document: { ...originalInbox.document, items: [b] },
  });
  reports.read(0);
  await vi.waitFor(() => expect(Object.keys(reports.read(0).reports)).toEqual(ids));
  show([
    { spaceId: "a" }, { spaceId: "b", isMember: false },
    { spaceId: "c", archived: true }, { spaceId: "d", permissions: [] },
  ]);
  const departed = reports.read(1);
  expect(resolveInboxItem(b, departed)).toBe("gone");
  inboxStore.setState({ document: {
    ...originalInbox.document, items: reconcileInbox([b], departed),
  } });
  expect(Object.keys(reports.read(1).reports)).toEqual(["a"]);

  show(all);
  reports.read(2);
  await vi.waitFor(() => expect(privateReportFacts).toHaveBeenCalledTimes(7));
  expect(emit.mock.calls.slice(4).map(([, quiet]) => quiet)).toEqual([true, true, true]);
  const a = pending("a");
  inboxStore.setState({ document: { ...originalInbox.document, items: [a] } });
  scopedSpaceQueryStore.getState().remove(SCOPED_SPACE_LIST_KEY);
  const unknown = reports.read(3);
  expect(unknown.reports).toEqual({});
  expect(resolveInboxItem(a, unknown)).toBe(null);
  show([]);
  const absent = reports.read(4);
  expect(resolveInboxItem(a, absent)).toBe("gone");
  inboxStore.setState({ document: {
    ...originalInbox.document, items: reconcileInbox([a], absent),
  } });
  expect(reports.read(4).reports).toEqual({});
  show([{ spaceId: "a" }]);
  reports.read(5);
  await vi.waitFor(() => expect(Object.keys(reports.read(5).reports)).toEqual(["a"]));
  expect(privateReportFacts).toHaveBeenCalledTimes(8);
  expect(emit.mock.lastCall?.[1]).toBe(true);

  let finish = () => {};
  const gate = new Promise<void>((resolve) => { finish = resolve; });
  vi.mocked(privateReportFacts).mockImplementationOnce(async (accountId, spaceId) => {
    await gate;
    return { accountId, spaceId, nextCursor: null, rows: [] };
  });
  reports.invalidate(event("spaceReports", "a"));
  reports.read(6);
  await vi.waitFor(() => expect(privateReportFacts).toHaveBeenCalledTimes(9));
  scopedSpaceQueryStore.getState().activateAccount("other");
  expect(reports.read(7).reports).toEqual({});
  reports.stop();
  show([{ spaceId: "a" }]);
  finish();
  await Promise.resolve();
  expect(reports.read(8).reports).toEqual({});
  expect(privateReportFacts).toHaveBeenCalledTimes(9);
});
