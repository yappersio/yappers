/** Pure evidence selection, consent payload and local comparison. */
export const REASONS = [1, 2, 3, 4, 5, 6, 7] as const;
export interface Evidence {
  channelId: string;
  messageId: string;
  authorId: string;
  createdAtMs: number;
  text: string;
  truncated: boolean;
}
export interface ReportTarget {
  kind: "message" | "person" | "space";
  name: string;
  spaceId: string | null;
  spaceName: string;
  accountId: string | null;
  channelId: string | null;
  messageId: string | null;
  /** Only messages already readable on this device, in conversation order. */
  evidence: Evidence[];
}
export interface ReportDraft {
  nonce: string;
  createdAtMs: number;
  target: ReportTarget;
  reason: number;
  note: string;
  include: boolean;
  block: boolean;
}
export function pendingReportSteps(
  draft: ReportDraft,
  progress: { saved: boolean; blocked: boolean },
): ("save" | "block")[] {
  const steps: ("save" | "block")[] = [];
  if (draft.target.spaceId && !progress.saved) steps.push("save");
  if (draft.block && draft.target.accountId && !progress.blocked) steps.push("block");
  return steps;
}
export function validNote(note: string): boolean {
  return (
    !/[\uD800-\uDFFF]/u.test(note) &&
    [...note].length <= 500 &&
    new TextEncoder().encode(note).length <= 2000
  );
}
export function selectEvidence(
  messages: readonly Evidence[],
  channelId: string,
  messageId: string,
): Evidence[] {
  const conversation = messages.filter((message) => message.channelId === channelId);
  const index = conversation.findIndex((message) => message.messageId === messageId);
  if (index < 0) return [];
  return conversation.slice(Math.max(0, index - 5), index + 1).map((message) => {
    const chars = [...message.text];
    return {
      ...message,
      text: chars.slice(0, 4000).join(""),
      truncated: message.truncated || chars.length > 4000,
    };
  });
}
export function evidenceCheck(
  snapshot: Evidence,
  canonical: Evidence | null,
): "matches" | "differs" | "notCheckable" {
  if (canonical === null) return "notCheckable";
  return snapshot.channelId === canonical.channelId &&
    snapshot.messageId === canonical.messageId &&
    snapshot.authorId === canonical.authorId &&
    snapshot.createdAtMs === canonical.createdAtMs &&
    (snapshot.truncated
      ? canonical.text.startsWith(snapshot.text)
      : snapshot.text === canonical.text)
    ? "matches"
    : "differs";
}
export function canSubmit(draft: ReportDraft): boolean {
  return REASONS.includes(draft.reason as 1)
    && validNote(draft.note) && draft.target.spaceId !== null;
}
