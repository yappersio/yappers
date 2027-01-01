// A friend's group invite goes out as a direct message at once (test 0.0.1 #73, #74): the backend
// signs a one-person invite, and its text travels to that friend as a DM, where it shows as an
// invite card. No options and no copy step; an invite held for an admin's approval is sent by the
// admin who approves it.

import { sendDirectMessage } from "../../bridge/backend";
import { inviteToGroup, type GroupInvitation } from "../../bridge/groupsBridge";
import {
  scopedTargetedInvites,
  type TargetedInviteRow,
} from "../../bridge/scopedTargetedInvitesBridge";
import { canonicalStore } from "../../state/canonical/canonicalStore";
import { sentInvitesBinding } from "../scopedSpaces/sentInvites";

/** Sends an approved invite; the link comes back when this admin cannot message that person. */
export async function deliverApprovedInvite(account: string, text: string, send = sendGroupInviteText) {
  try {
    await send(account, text);
    return null;
  } catch {
    return { account, text };
  }
}

/** What became of one friend's invite: sent as a DM, or held until an admin approves it. */
export type GroupInviteOutcome = "sent" | "pending";

/** Sends a signed invitation to its friend as a direct message; rejects when either step fails. */
export async function deliverGroupInvitation(
  invitation: GroupInvitation,
): Promise<GroupInviteOutcome> {
  if (invitation.failed) throw new Error("Group invitation failed");
  if (invitation.pendingApproval || invitation.linkText === null) return "pending";
  await sendGroupInviteText(invitation.accountId, invitation.linkText);
  return "sent";
}

/** Invites one friend to the group and sends them the invite as a direct message. */
export async function sendGroupInvite(groupId: string, accountId: string): Promise<GroupInviteOutcome> {
  return deliverGroupInvitation(await inviteToGroup(groupId, accountId));
}

/** Sends an invite's text to `accountId` as a direct message (an approved request's invite too). */
export async function sendGroupInviteText(accountId: string, linkText: string): Promise<void> {
  const response = await sendDirectMessage(accountId, linkText);
  if (response.snapshot !== null) canonicalStore.getState().acceptSnapshot(response.snapshot);
}

/** Pages of this account's invites a group list reads at most. */
const MAX_INVITE_PAGES = 4;

/**
 * The people this account invited who have not joined yet, by account: an invite still open is
 * "invited", one held for an admin's approval "pending". Empty when this account may not invite.
 */
export async function readOpenGroupInvites(
  groupId: string,
): Promise<ReadonlyMap<string, "invited" | "pending">> {
  const binding = sentInvitesBinding(canonicalStore.getState(), groupId);
  const open = new Map<string, "invited" | "pending">();
  if (binding === null) return open;
  const rows: TargetedInviteRow[] = [];
  let cursor: string | null = null;
  for (let page = 0; page < MAX_INVITE_PAGES; page += 1) {
    const read = await scopedTargetedInvites(binding, cursor);
    rows.push(...read.rows);
    cursor = read.nextCursor;
    if (cursor === null) break;
  }
  for (const row of rows) {
    if (row.lifecycle === "available") open.set(row.targetAccountId, "invited");
    else if (row.lifecycle === "held" && !open.has(row.targetAccountId)) {
      open.set(row.targetAccountId, "pending");
    }
  }
  return open;
}
