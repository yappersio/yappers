import { SCOPED_SPACE_LIST_KEY } from "../scopedSpaces/scopedSpaceQueryRuntime";
import { create } from "zustand";
import { canonicalStore } from "../../state/canonical/canonicalStore";
import { scopedSpaceQueryStore } from "../scopedSpaces/scopedSpaceQueryStore";
import { reportStaffOf } from "./useReportStaff";
import { groupDataSnapshot } from "../groups/groupData";
import { productRouter } from "../../app/router/router";
import { selectEvidence, type ReportTarget } from "./reportModel";
type ReportOverlay =
  | { kind: "closed" }
  | { kind: "compose"; target: ReportTarget; account: string }
  | { kind: "queue"; space: string; account: string };
export const reportStore = create<{
  overlay: ReportOverlay;
  open(target: ReportTarget, account: string): void;
  openQueue(account: string, space: string): void;
  close(): void;
}>((set) => ({
  overlay: { kind: "closed" },
  open: (target, account) => set({ overlay: { kind: "compose", target, account } }),
  openQueue: (account, space) => set({ overlay: { kind: "queue", account, space } }),
  close: () => set({ overlay: { kind: "closed" } }),
}));
export function canReportSpace(spaceId: string | null): spaceId is string {
  return spaceId !== null && !groupDataSnapshot().groups.some((group) => group.groupId === spaceId);
}
export function openReport(target: ReportTarget) {
  if (!canReportSpace(target.spaceId)) return;
  const load = canonicalStore.getState().loadState;
  if (load.kind !== "ready" || load.snapshot.account.state !== "ready") return;
  reportStore.getState().open(target, load.snapshot.account.accountId);
}
export function personReport(
  accountId: string,
  name: string,
  spaceId: string,
): ReportTarget {
  const entry = scopedSpaceQueryStore.getState().entries[SCOPED_SPACE_LIST_KEY];
  const space =
    entry?.kind === "spaceList" ? entry.spaces.find((s) => s.spaceId === spaceId) : null;
  return {
    kind: "person",
    name,
    spaceId,
    spaceName: space?.name ?? "",
    accountId,
    channelId: null,
    messageId: null,
    evidence: [],
  };
}
export function scopedMessageReport(
  spaceId: string,
  channelId: string,
  messageId: string,
  accountId: string,
  name: string,
): ReportTarget {
  const entries = Object.values(scopedSpaceQueryStore.getState().entries);
  const load = canonicalStore.getState().loadState;
  const contact =
    load.kind === "ready" && load.snapshot.account.state === "ready"
      ? load.snapshot.account.contacts.find((c) => c.accountId === accountId)
      : null;
  const member = entries
    .flatMap((e) => (e.kind === "members" ? e.members : []))
    .find((m) => m.accountId === accountId);
  name = contact?.profile?.displayName ?? member?.displayName ?? name;
  const page = entries.find(
    (e) => e.kind === "messages" && e.spaceId === spaceId && e.channelId === channelId,
  );
  const readable = (page?.kind === "messages" ? page.messages.slice().reverse() : []).flatMap(
    (m) => m.content.kind === "available" ? [{
      channelId,
      messageId: m.createOperationId,
      authorId: m.authorAccountId,
      createdAtMs: m.createdAtMs,
      text: m.content.text ?? "",
    }] : [],
  );
  return {
    ...personReport(accountId, name, spaceId),
    kind: "message",
    channelId,
    messageId,
    evidence: selectEvidence(readable, channelId, messageId),
  };
}
export function profileReport(accountId: string, name: string) {
  const match = /^\/spaces\/([a-f0-9]{64})(?:\/|$)/u.exec(productRouter.state.location.pathname);
  // The Space's owner, Admins and moderators cannot be reported (0.0.1 test #49).
  return match && canReportSpace(match[1]) && !reportStaffOf(scopedSpaceQueryStore.getState(), match[1]).has(accountId)
    ? personReport(accountId, name, match[1])
    : null;
}
