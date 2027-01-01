// Pure model for the bot screens: which rooms the picker offers, the invite a
// bot gets for one of them, the unpair confirmation, and what one closed bot
// answer means. Kept apart from the components so the behaviour can be
// tested without rendering them.

import type { GroupInfo, GroupInvitation } from "../../bridge/groupsBridge";
import type { ScopedSpaceListResponse } from "../../bridge/scopedSpacesBridge";
import type { BotAddOutcomeCode } from "../../bridge/botAddBridge";
import type { ConfirmActionResult } from "../../shared/ui/overlay/confirmQueue";
import type { ConfirmRequest } from "../../shared/ui/overlay/useConfirm";

export interface BotRoomChoice {
  id: string;
  name: string;
  kind: "space" | "group";
}

/** Whether the bot `account` has still neither arrived nor let its pairing run out. */
export function pairingPending(account: string, current: { pairing: string[]; bots: { account: string }[] }) {
  return current.pairing.includes(account) && !current.bots.some(bot => bot.account === account);
}

/** Rooms the account may invite a bot to: Spaces it administers and groups it may add members to. */
export function botAddableRooms(
  spaces: ScopedSpaceListResponse,
  groups: readonly GroupInfo[],
): BotRoomChoice[] {
  const byId = new Map<string, BotRoomChoice>();
  for (const space of spaces.spaces) {
    if (
      !space.archived &&
      (space.isOwner || space.isAdmin || space.permissions.includes("invite"))
    ) {
      byId.set(space.spaceId, { id: space.spaceId, name: space.name, kind: "space" });
    }
  }
  for (const group of groups) {
    if (group.canInvite && !group.archived) {
      byId.set(group.groupId, { id: group.groupId, name: group.name, kind: "group" });
    }
  }
  return [...byId.values()].sort((a, b) => a.name.localeCompare(b.name));
}

/** Whether a closed bot answer means the bot is in the room. */
export function botAddSucceeded(outcome: BotAddOutcomeCode): boolean {
  return outcome === "joined" || outcome === "already_member";
}

/** The invite a bot gets for one room: a link, or nothing while an admin must approve it. */
export type BotRoomInvite = { kind: "link"; linkText: string } | { kind: "pending" };

export interface BotRoomInviteMakers {
  inviteToGroup(groupId: string, accountId: string): Promise<GroupInvitation>;
  createInviteLink(spaceId: string, accountId: string): Promise<{ linkText: string }>;
}

/**
 * The same targeted invite a person would get. A group's follows the group's
 * own rules: one waiting for an admin's approval is never sent to the bot.
 */
export async function botRoomInvite(
  room: BotRoomChoice,
  bot: string,
  makers: BotRoomInviteMakers,
): Promise<BotRoomInvite> {
  if (room.kind === "group") {
    const invitation = await makers.inviteToGroup(room.id, bot);
    if (invitation.pendingApproval || invitation.linkText === null) return { kind: "pending" };
    return { kind: "link", linkText: invitation.linkText };
  }
  return { kind: "link", linkText: (await makers.createInviteLink(room.id, bot)).linkText };
}

export interface BotUnpairText {
  unpairTitle: string;
  unpairDescription: string;
  unpairConfirm: string;
}

/** The confirmation an unpair asks for; nothing is sent before it is confirmed. */
export function botUnpairRequest(
  bot: string,
  text: BotUnpairText,
  cancelLabel: string,
  run: () => Promise<ConfirmActionResult<void>>,
): ConfirmRequest {
  return {
    title: text.unpairTitle,
    description: text.unpairDescription,
    confirmLabel: text.unpairConfirm,
    cancelLabel,
    tone: "danger",
    target: { key: `bot-unpair:${bot}`, isCurrent: () => true },
    action: () => run(),
  };
}
