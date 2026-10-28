import { create } from "zustand";
import { canonicalStore } from "../../state/canonical/canonicalStore";
import { scopedSpaceQueryStore } from "../scopedSpaces/scopedSpaceQueryStore";
import { groupDataSnapshot } from "../groups/groupData";
import { productRouter } from "../../app/router/router";
import { selectEvidence, type ReportTarget } from "./reportModel";
export const reportStore = create<{
  target: ReportTarget | null;
  account: string;
  open(target: ReportTarget, account: string): void;
  close(): void;
}>((set) => ({
  target: null,
  account: "",
  open: (target, account) => set({ target, account }),
  close: () => set({ target: null, account: "" }),
}));
export function openReport(target: ReportTarget) {
  const load = canonicalStore.getState().loadState;
  if (load.kind !== "ready" || load.snapshot.account.state !== "ready") return;
  const groups = groupDataSnapshot();
  const privateTarget = groups.groups.some((group) => group.groupId === target.spaceId);
  reportStore
    .getState()
    .open(
      { ...target, spaceId: privateTarget ? null : target.spaceId },
      load.snapshot.account.accountId,
    );
}
export function personReport(
  accountId: string,
  name: string,
  spaceId: string | null = null,
): ReportTarget {
  const entry = Object.values(scopedSpaceQueryStore.getState().entries).find(
    (e) => e.kind === "spaceList",
  );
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
  messageAtMs?: number,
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
  const ordered = page?.kind === "messages" ? page.messages.slice().reverse() : [];
  const index = ordered.findIndex((m) => m.createOperationId === messageId);
  const evidence =
    index < 0
      ? []
      : ordered.slice(Math.max(0, index - 5), index + 1).flatMap((m) =>
          m.content.kind === "available"
            ? [
                {
                  channelId,
                  messageId: m.createOperationId,
                  authorId: m.authorAccountId,
                  createdAtMs: m.createdAtMs,
                  text: m.content.text ?? "",
                  truncated: false,
                },
              ]
            : [],
        );
  return {
    ...personReport(accountId, name, spaceId),
    kind: "message",
    channelId,
    messageId,
    messageAtMs,
    evidence: selectEvidence(evidence, channelId, messageId),
  };
}
export function profileReport(accountId: string, name: string) {
  const match = /^\/spaces\/([a-f0-9]{64})(?:\/|$)/u.exec(productRouter.state.location.pathname);
  return personReport(accountId, name, match?.[1] ?? null);
}
