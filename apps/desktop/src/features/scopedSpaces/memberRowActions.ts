import { canReportSpace, openReport, personReport } from "../reporting/reportStore";
import { createElement } from "react";
import {
  Ban, Crown, Eraser, Flag, LogOut, MessageCircle, Scissors, ShieldMinus, ShieldPlus, Tags, Undo2,
  UserMinus, UserPlus,
} from "lucide-react";
import type { MessageCatalog } from "../../i18n/types";
import type { ScopedSpaceModeration } from "../../bridge/scopedModerationBridge";
import type { ScopedPermission } from "../../bridge/scopedRolesBridge";
import type { HubMenuEntry } from "../../shared/ui/primitive/HubMenu";
import { memberRelationActions, type MemberRelation, type MemberRelationAction } from "./memberRelation";
import type { MemberView } from "./memberSections";
import type { ScopedModerationTarget } from "./scopedModerationActions";
import { scopedMemberMenuActions, type ScopedLocalStanding } from "./scopedRoleModel";
import type { ScopedQueryEntry } from "./scopedSpaceQueryStore";
function memberRowOf(accountId: string): HTMLElement | null {
  return document.querySelector<HTMLElement>(`[data-scope="space-members"][data-part="row"][data-account-id="${CSS.escape(accountId)}"]`);
}
/** What every row of one panel shares: the Space, the reader's standing and the calls rows make. */
export interface MemberRowContext {
  spaceId: string;
  readerAccountId?: string | null;
  standing: ScopedLocalStanding;
  /** The reader's moderation standing; `null` until known (no row offers anything before). */
  moderation: ScopedSpaceModeration | null;
  rolesEntry: ScopedQueryEntry | null;
  held: readonly ScopedPermission[];
  /** Whether the reader hides its own status from others (the presence opt-out). */
  hidingSelf: boolean;
  nowMs: number;
  /** A row's element for the list's FLIP moves, by item key (`null` when it unmounts). */
  register(key: string, element: HTMLElement | null): void;
  onModerate(target: ScopedModerationTarget, name: string): void;
  /**
   * Opens the owner's ownership transfer to this member (S38); focus lands on
   * `focusTarget` (the member's row) after it, or when its opener is gone.
   */
  onTransfer(accountId: string, name: string, focusTarget: () => HTMLElement | null): void;
  /** The reader's standing with an account (its contact state, or null): which person actions show. */
  relationOf(accountId: string): MemberRelation;
  /** Runs a person action (Message, Add friend, Block, Unblock) for any reader. */
  onRelation(action: MemberRelationAction, accountId: string, name: string): void;
  /** The accounts an Add friend request is on its way to: their item says so, disabled. */
  sendingFriendRequests: ReadonlySet<string>;
}

type SpacesText = MessageCatalog["scopedSpaces"];

export function memberMenuItems(
  view: MemberView,
  context: MemberRowContext,
  messages: MessageCatalog,
  onViewRoles?: () => void,
): HubMenuEntry[] {
  const text = messages.scopedSpaces;
  const { moderation, standing, onModerate, onTransfer } = context;
  const member = view.member;
  const items: HubMenuEntry[] = [];
  const accountId = member.accountId;
  // Every reader's person actions on another member, before the gated ones.
  if (!member.isLocal) {
    const sending = context.sendingFriendRequests.has(accountId);
    for (const action of memberRelationActions(context.relationOf(accountId))) {
      items.push(relationItem(action, () => context.onRelation(action, accountId, view.name), text, sending));
    }
    if (canReportSpace(context.spaceId)) {
      items.push({
        id: "report", label: messages.reporting.report, tone: "danger",
        icon: createElement(Flag, { "aria-hidden": true, size: 15 }),
        onSelect: () => openReport(personReport(accountId, view.name, context.spaceId)),
      });
    }
  }
  if (view.roles.length > 0 && onViewRoles !== undefined) {
    items.push({
      id: "viewRoles",
      label: text.memberRolesLabel(view.name),
      icon: createElement(Tags, { "aria-hidden": true, size: 15 }),
      onSelect: onViewRoles,
    });
  }
  const gatedFrom = items.length;
  if (moderation !== null && member.isLocal && !member.isOwner && moderation.canLeave) {
    items.push({
      id: "leave",
      label: text.leaveSpace,
      tone: "danger",
      icon: createElement(LogOut, { "aria-hidden": true, size: 15 }),
      onSelect: () => onModerate({ kind: "leave" }, view.name),
    });
  }
  for (const action of scopedMemberMenuActions(standing, moderation, member)) {
    switch (action) {
      case "kick":
        items.push({
          id: action,
          label: text.removeMember,
          tone: "danger",
          icon: createElement(UserMinus, { "aria-hidden": true, size: 15 }),
          onSelect: () => onModerate({ kind: "kick", accountId }, view.name),
        });
        break;
      case "ban":
        items.push({
          id: action,
          label: text.banMember,
          tone: "danger",
          icon: createElement(Ban, { "aria-hidden": true, size: 15 }),
          onSelect: () => onModerate({ kind: "ban", accountId }, view.name),
        });
        break;
      case "purge":
        items.push({
          id: action,
          label: text.deleteRecentMessages,
          tone: "danger",
          icon: createElement(Eraser, { "aria-hidden": true, size: 15 }),
          onSelect: () => onModerate({ kind: "purge", accountId }, view.name),
        });
        break;
      case "cutUse":
        items.push({
          id: action,
          label: text.cutUse,
          tone: "danger",
          icon: createElement(Scissors, { "aria-hidden": true, size: 15 }),
          onSelect: () => onModerate({ kind: "cutUse", accountId }, view.name),
        });
        break;
      case "appointAdmin":
        items.push({
          id: action,
          label: text.makeAdmin,
          icon: createElement(ShieldPlus, { "aria-hidden": true, size: 15 }),
          onSelect: () => onModerate({ kind: "appointAdmin", accountId }, view.name),
        });
        break;
      case "removeAdmin":
        items.push({
          id: action,
          label: text.removeAdmin,
          tone: "danger",
          icon: createElement(ShieldMinus, { "aria-hidden": true, size: 15 }),
          onSelect: () => onModerate({ kind: "removeAdmin", accountId }, view.name),
        });
        break;
      case "transferOwnership":
        items.push({
          id: action,
          label: text.transferOwnershipEllipsis,
          tone: "danger",
          icon: createElement(Crown, { "aria-hidden": true, size: 15 }),
          onSelect: () => onTransfer(accountId, view.name, () => memberRowOf(accountId)),
        });
        break;
    }
  }
  // The gated actions stand apart from the person actions.
  if (gatedFrom > 0 && items.length > gatedFrom) items.splice(gatedFrom, 0, { kind: "separator", id: "gated" });
  return items;
}

/** One person action as a menu item; Add friend says "Sending request" while `sending`. */
export function relationItem(
  action: MemberRelationAction,
  onSelect: () => void,
  text: SpacesText,
  sending: boolean,
): HubMenuEntry {
  switch (action) {
    case "message":
      return { id: action, label: text.memberMessage, icon: createElement(MessageCircle, { "aria-hidden": true, size: 15 }), onSelect };
    case "addFriend":
      return {
        id: action,
        label: sending ? text.memberAddFriendSending : text.memberAddFriend,
        icon: createElement(UserPlus, { "aria-hidden": true, size: 15 }),
        disabled: sending,
        onSelect,
      };
    case "removeFriend":
      return {
        id: action,
        label: text.memberRemoveFriend,
        tone: "danger",
        icon: createElement(UserMinus, { "aria-hidden": true, size: 15 }),
        onSelect,
      };
    case "block":
      return { id: action, label: text.memberBlock, tone: "danger", icon: createElement(Ban, { "aria-hidden": true, size: 15 }), onSelect };
    case "unblock":
      return { id: action, label: text.memberUnblock, icon: createElement(Undo2, { "aria-hidden": true, size: 15 }), onSelect };
  }
}

/**
 * A row's tools: Manage roles where `canManageScopedMemberRoles` allows it,
 * and More with the row's menu items (`memberMenuItems`).
 */
