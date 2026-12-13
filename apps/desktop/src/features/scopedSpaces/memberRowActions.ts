import { holdsReportModeration } from "../reporting/reportPermissions";
import { canReportSpace, openReport, personReport } from "../reporting/reportStore";
import { createElement } from "react";
import {
  Ban, Crown, Eraser, Flag, LogOut, MessageCircle, ShieldMinus, ShieldPlus, Tags, Timer, TimerOff,
  Undo2, UserMinus, UserPlus,
} from "lucide-react";
import type { MessageCatalog } from "../../i18n/types";
import type { ScopedSpaceModeration } from "../../bridge/scopedModerationBridge";
import type { ScopedPermission } from "../../bridge/scopedRolesBridge";
import { toast } from "../../shared/ui/overlay/toast";
import type { HubMenuEntry } from "../../shared/ui/primitive/HubMenu";
import type { ScopedRoleSummary } from "../../bridge/scopedRolesBridge";
import { memberRelationActions, type MemberRelation, type MemberRelationAction } from "./memberRelation";
import type { MemberView } from "./memberSections";
import type { ScopedModerationTarget } from "./scopedModerationActions";
import { grantBotMirror, setScopedMemberRoleAction } from "./scopedRoleActions";
import type { ScopedActionResult } from "./scopedSpaceActions";
import {
  canManageScopedMemberRoles,
  scopedMemberMenuActions,
  scopedRoleToggleEnabled,
  type ScopedLocalStanding,
} from "./scopedRoleModel";
import { scopedSpaceQueryStore, type ScopedQueryEntry } from "./scopedSpaceQueryStore";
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
  /** When each member in timeout is let back in, by account (`ScopedSpaceModeration.timedOut`); absent where no row shows them. */
  timeouts?: ReadonlyMap<string, number>;
  /** The panel's multi-select while it is on: a click on a row ticks it instead of opening the profile. */
  selection?: {
    selected: ReadonlySet<string>;
    /** Ticks or unticks `accountId`; `range` ticks everything since the last click too. */
    onToggle(accountId: string, range: boolean): void;
  };
  /** Whether the reader hides its own status from others (the presence opt-out). */
  hidingSelf: boolean;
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
  /** Whether the reader's person actions (Message, Add friend, Block, Report) show on a row. */
  personActions?: boolean;
  /** Whether the row's own Manage roles popover shows; Space settings keeps roles in the menu. */
  roleControl?: boolean;
  /** A role change the caller asks about first; `run` performs it and returns the backend result. */
  confirmRoleToggle?(
    member: Pick<MemberView, "accountId" | "name">,
    role: ScopedRoleSummary,
    assign: boolean,
    run: () => Promise<ScopedActionResult>,
  ): void;
}

type SpacesText = MessageCatalog["scopedSpaces"];

/**
 * The Roles submenu of a member's context menu (0.0.1 test #98; pure): every role of the Space as a
 * checkable item, checked while the member holds it, a click toggling it at once (`toggle`). A role
 * the reader may not grant -- one carrying a permission the reader lacks -- is disabled unless the
 * member already holds it (a held role can always be taken off). `null` for a reader who may not
 * manage this member's roles, or a Space with no roles.
 */
export function memberRolesSubmenu(
  view: Pick<MemberView, "member" | "name">,
  standing: ScopedLocalStanding,
  held: readonly ScopedPermission[],
  roles: readonly ScopedRoleSummary[],
  label: string,
  toggle: (role: ScopedRoleSummary, assign: boolean) => void,
): HubMenuEntry | null {
  if (roles.length === 0 || !canManageScopedMemberRoles(standing, view.member)) return null;
  return {
    kind: "submenu",
    id: "roles",
    label,
    icon: createElement(Tags, { "aria-hidden": true, size: 15 }),
    items: roles.map((role) => {
      const assigned = view.member.roleIds.includes(role.roleId);
      return {
        kind: "checkbox" as const,
        id: `role-${role.roleId}`,
        label: role.name,
        checked: assigned,
        disabled: !scopedRoleToggleEnabled(role, assigned, held),
        onCheckedChange: (checked: boolean) => toggle(role, checked),
      };
    }),
  };
}

export function canGrantBotMirror(member: MemberView["member"], standing: ScopedLocalStanding,
  roles: readonly ScopedRoleSummary[]): boolean {
  return member.automated === true && !member.isLocal && !member.isOwner && !member.isAdmin &&
    canManageScopedMemberRoles(standing, member) && standing.permissions.includes("mirror_space") &&
    !roles.some(role => member.roleIds.includes(role.roleId) &&
      (role.permissions.includes("mirror_space") || role.permissions.includes("manage_space")));
}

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
  if (context.personActions !== false && !member.isLocal) {
    const sending = context.sendingFriendRequests.has(accountId);
    for (const action of memberRelationActions(context.relationOf(accountId))) {
      items.push(relationItem(action, () => context.onRelation(action, accountId, view.name), text, sending));
    }
    // The Space's owner, Admins and moderators cannot be reported (0.0.1 test #49).
    const roles = context.rolesEntry?.kind === "roles" ? context.rolesEntry.roles : [];
    if (canReportSpace(context.spaceId) && !holdsReportModeration(member, roles)) {
      items.push({
        id: "report", label: messages.reporting.report, tone: "danger",
        icon: createElement(Flag, { "aria-hidden": true, size: 15 }),
        onSelect: () => openReport(personReport(accountId, view.name, context.spaceId)),
      });
    }
  }
  const allRoles = context.rolesEntry?.kind === "roles" ? context.rolesEntry.roles : [];
  if (canGrantBotMirror(member, standing, allRoles)) {
    items.push({
      id: "grant-bot-mirror",
      label: text.grantBotMirror,
      icon: createElement(ShieldPlus, { "aria-hidden": true, size: 15 }),
      onSelect: () => {
        void grantBotMirror(scopedSpaceQueryStore, context.spaceId, accountId, text.mirrorRole).then(result => {
          if (!result.ok) toast.show({ tone: "danger", title: text.memberRoleFailed(text.mirrorRole),
            description: text.errorMessage(result.errorCode) });
        });
      },
    });
  }
  const runRoleToggle = async (
    role: ScopedRoleSummary,
    assign: boolean,
    report: boolean,
  ): Promise<ScopedActionResult> => {
    const result = await setScopedMemberRoleAction(scopedSpaceQueryStore, context.spaceId, role.roleId, accountId, assign);
    if (!result.ok && report) {
      toast.show({
        tone: "danger",
        title: text.memberRoleFailed(role.name),
        description: text.errorMessage(result.errorCode),
        dedupeKey: `member-role:${accountId}:${role.roleId}`,
      });
    }
    return result;
  };
  const rolesMenu = memberRolesSubmenu(view, standing, context.held, allRoles, text.memberRolesMenu, (role, assign) => {
    const confirmed = context.confirmRoleToggle !== undefined;
    const run = () => runRoleToggle(role, assign, !confirmed);
    if (confirmed) context.confirmRoleToggle?.(view, role, assign, run);
    else void run();
  });
  if (rolesMenu !== null) {
    items.push(rolesMenu);
  } else if (view.roles.length > 0 && onViewRoles !== undefined) {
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
  const timedOutUntil = context.timeouts?.get(accountId);
  const timedOut = timedOutUntil !== undefined && timedOutUntil > Date.now();
  for (const action of scopedMemberMenuActions(standing, moderation, member, timedOut)) {
    switch (action) {
      case "timeout":
        items.push({
          id: action,
          label: text.timeoutMember,
          icon: createElement(Timer, { "aria-hidden": true, size: 15 }),
          onSelect: () => onModerate({ kind: "timeout", accountId }, view.name),
        });
        break;
      case "removeTimeout":
        items.push({
          id: action,
          label: text.timeoutRemove,
          icon: createElement(TimerOff, { "aria-hidden": true, size: 15 }),
          onSelect: () => onModerate({ kind: "removeTimeout", accountId }, view.name),
        });
        break;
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
      case "offerOwnership":
        items.push({
          id: action,
          label: text.offerOwnershipEllipsis,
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
