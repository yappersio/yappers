import { personPresenceLabel } from "../../shared/presence/personPresence";
import { usePersonPresenceLookup } from "../../shared/presence/contactPresenceStore";
import { anatomyProps } from "../../shared/ui/anatomy";
import {
  Ban,
  Crown,
  LogOut,
  MessageCircle,
  MoreHorizontal,
  Scissors,
  ShieldMinus,
  ShieldPlus,
  Tags,
  TriangleAlert,
  Undo2,
  UserMinus,
  UserPlus,
} from "lucide-react";
import { memo, useCallback, useState, type KeyboardEvent, type MouseEvent } from "react";

import type { ScopedSpaceModeration } from "../../bridge/scopedModerationBridge";
import type { ScopedPermission } from "../../bridge/scopedRolesBridge";
import { useI18n } from "../../i18n/I18nProvider";
import { userTextLang } from "../../shared/theme/userTextLang";
import { HubDialog } from "../../shared/ui/overlay/HubDialog";
import { HubAvatar } from "../../shared/ui/primitive/HubAvatar";
import {
  HubContextMenuLayer,
  HubMenu,
  type ContextMenuPosition,
  type HubMenuEntry,
} from "../../shared/ui/primitive/HubMenu";

import { ScopedMemberHeldRoles, ScopedMemberRolesControl } from "./ScopedMemberRolesControl";
import { ScopedRoleBadge, roleNameStyle, useRoleColor } from "./ScopedRoleName";
import { memberRelationActions, type MemberRelation, type MemberRelationAction } from "./memberRelation";
import { MEMBER_ROLE_CHIP_HEIGHT, type MemberView } from "./memberSections";
import type { ScopedModerationTarget } from "./scopedModerationActions";
import {
  canManageScopedMemberRoles,
  scopedMemberMenuActions,
  type ScopedLocalStanding,
} from "./scopedRoleModel";
import type { ScopedQueryEntry } from "./scopedSpaceQueryStore";
import { openPersonProfile } from "../profile/PersonProfileModal";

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

type SpacesText = ReturnType<typeof useI18n>["messages"]["scopedSpaces"];

/** Whether a key on a member row opens its context menu: the Menu key, or Shift+F10. */
export function opensContextMenu(key: string, shiftKey: boolean): boolean {
  return key === "ContextMenu" || (shiftKey && key === "F10");
}

/**
 * One member in the members panel (design-system 10.4): the avatar with its
 * presence dot, the name as the panel knows it ("(you)" on the reader's own
 * row) and the member's standing (Owner, Admin, else their first role), a
 * line saying what presence proved (this device, online, when they were
 * last seen) with this device's path and round trip where a live session
 * exists, the same path as the end column some dialects print, and the row's
 * tools: Manage roles and More (remove, ban, Admin, the owner's Transfer
 * ownership; Leave Space on your own row), shown on hover and focus; More's
 * items open as a context menu too (right click, the Menu key or Shift+F10
 * on the row). Every part renders in every experience;
 * each skin shows the ones its mockup draws. The row is one stop of the
 * list's roving focus (`tabbable`); its tools join it only while it is the
 * list's active row. Memoized: the list re-renders only rows that changed.
 */
export const ScopedMemberRow = memo(function ScopedMemberRow({
  itemKey,
  view,
  height,
  avatar,
  tabbable,
  context,
  offset,
}: {
  itemKey: string;
  view: MemberView;
  height: number;
  avatar: 24 | 32;
  tabbable: boolean;
  context: MemberRowContext;
  /** The windowed list's placement from its top; in flow without one. */
  offset?: number;
}) {
  const { messages, localeTag } = useI18n();
  const text = messages.scopedSpaces;
  const admin = messages.spaceAdmin;
  const presenceOf = usePersonPresenceLookup(context.readerAccountId);
  const register = context.register;
  const ref = useCallback((element: HTMLElement | null) => register(itemKey, element), [itemKey, register]);
  const [menu, setMenu] = useState<{
    position: ContextMenuPosition;
    anchor: HTMLElement | null;
  } | null>(null);
  const [rolesShown, setRolesShown] = useState(false);
  const items = memberMenuItems(view, context, text, () => setRolesShown(true));
  // An offline member's name is dimmed like the rest of the row, so it wears no role colour.
  const nameColor = useRoleColor(view.presence === "offline" ? null : view.look.color);
  const tag = view.isOwner
    ? { kind: "owner", label: text.ownerBadge }
    : view.isAdmin
      ? { kind: "admin", label: text.adminBadge }
      : null;

  let status = "";
  if (view.isLocal) {
    status = context.hidingSelf ? admin.thisDeviceHidden : admin.thisDevice;
  } else {
    const friend = context.relationOf(view.accountId) === "accepted" ? presenceOf(view.accountId) : null;
    const scoped = view.presence === "unknown" ? null : { state: view.presence, hidden: false, lastSeenMs: view.lastSeenMs };
    const evidence = friend?.presence !== null && friend?.presence !== undefined && friend.presence.state !== "unknown" ? friend.presence : scoped;
    if (evidence !== null) status = personPresenceLabel(evidence, friend?.chosenStatus ?? null, context.nowMs, localeTag, admin).label;
  }

  const path = view.path === "direct" || view.path === "relayed" ? view.path : null;
  const tabIndex = tabbable ? 0 : -1;

  function openMenuFromPointer(event: MouseEvent<HTMLElement>) {
    if (items.length === 0) return;
    event.preventDefault();
    event.currentTarget.focus({ preventScroll: true });
    setMenu({ position: { x: event.clientX, y: event.clientY }, anchor: null });
  }

  function openMenuFromKeyboard(event: KeyboardEvent<HTMLElement>) {
    if (event.target !== event.currentTarget) return;
    if (event.key === "Enter") {
      event.preventDefault();
      openPersonProfile(view.accountId);
      return;
    }
    if (items.length === 0) return;
    if (!opensContextMenu(event.key, event.shiftKey)) return;
    event.preventDefault();
    const rect = event.currentTarget.getBoundingClientRect();
    setMenu({ position: { x: rect.left, y: rect.bottom }, anchor: event.currentTarget });
  }

  return (
    <>
      <div
        ref={ref}
        role="listitem"
        tabIndex={tabIndex}
        data-scope="space-members"
        data-part="row"
        data-key={itemKey}
        data-account-id={view.accountId}
        data-presence={view.presence}
        data-path={path ?? undefined}
        data-self={view.isLocal ? "" : undefined}
        data-has-role-chips={tag !== null || view.roles.length > 0 ? "" : undefined}
        onContextMenu={openMenuFromPointer}
        onKeyDown={openMenuFromKeyboard}
        onClick={(event) => {
          // The row's own buttons (More, the extra roles) act on their own.
          if (event.target instanceof Element && event.target.closest("button") !== null) return;
          openPersonProfile(view.accountId);
        }}
        data-focus-origin="person-profile-trigger"
        style={
          offset === undefined
            ? { height }
            : { position: "absolute", top: 0, insetInline: 0, height, transform: `translateY(${offset}px)` }
        } className="hub-has-scope hub-scope-space-members hub-has-part hub-part-row"
      >
        <span data-scope="space-members" data-part="avatar" data-size={avatar} className="hub-has-scope hub-scope-space-members hub-has-part hub-part-avatar">
          <HubAvatar seed={view.accountId} name={view.name} size={avatar === 24 ? "md" : "lg"} standalone={false} />
          {view.presence !== "unknown" && (
            <span data-scope="space-members" data-part="presence" data-presence={view.presence} aria-hidden="true" className="hub-has-scope hub-scope-space-members hub-has-part hub-part-presence" />
          )}
        </span>
        <span data-scope="space-members" data-part="text" className="hub-has-scope hub-scope-space-members hub-has-part hub-part-text">
          <span data-scope="space-members" data-part="name" className="hub-has-scope hub-scope-space-members hub-has-part hub-part-name">
            <span
              data-scope="space-members"
              data-part="name-text"
              data-name-kind={view.nameKind}
              lang={userTextLang(view.name)}
              style={roleNameStyle(nameColor)} className="hub-has-scope hub-scope-space-members hub-has-part hub-part-name-text"
            >
              {view.name}
            </span>
            {view.look.badge !== null && view.look.badgeRoleName !== null && (
              <ScopedRoleBadge
                badge={view.look.badge}
                roleName={view.look.badgeRoleName}
                color={nameColor}
              />
            )}
            {view.isLocal && (
              <span data-scope="space-members" data-part="you" className="hub-has-scope hub-scope-space-members hub-has-part hub-part-you">
                {admin.youSuffix}
              </span>
            )}
            {view.isLocal && (
              <span data-scope="space-members" data-part="you-tag" aria-hidden="true" className="hub-has-scope hub-scope-space-members hub-has-part hub-part-you-tag">
                {admin.youTag}
              </span>
            )}
          </span>
          {(tag !== null || view.roles.length > 0 || view.mirror === true) && (
            <span data-scope="space-members" data-part="role-chips" style={{ height: MEMBER_ROLE_CHIP_HEIGHT }} className="hub-has-scope hub-scope-space-members hub-has-part hub-part-role-chips">
              {tag !== null && (
                <span data-scope="space-members" data-part="role-chip" data-role={tag.kind} className="hub-has-scope hub-scope-space-members hub-has-part hub-part-role-chip">
                  {tag.label}
                </span>
              )}
              {view.mirror === true && (
                <span data-scope="space-members" data-part="role-chip" data-role="role"
                  title={text.mirrorBadgeHelp} className="hub-has-scope hub-scope-space-members hub-has-part hub-part-role-chip">
                  {text.mirrorBadge}
                </span>
              )}
              {view.roles.slice(0, 2).map((role) => (
                <span
                  key={role.roleId}
                  data-scope="space-members"
                  data-part="role-chip"
                  data-role="role"
                  lang={userTextLang(role.name)}
                  title={role.name} className="hub-has-scope hub-scope-space-members hub-has-part hub-part-role-chip"
                >
                  {role.name}
                </span>
              ))}
              {view.roles.length > 2 && (
                <button
                  type="button"
                  data-scope="space-members"
                  data-part="role-more"
                  aria-label={text.memberRolesLabel(view.name)}
                  tabIndex={tabIndex}
                  onClick={() => setRolesShown(true)} className="hub-has-scope hub-scope-space-members hub-has-part hub-part-role-more"
                >
                  +{view.roles.length - 2}
                </button>
              )}
            </span>
          )}
          {status !== "" && (
            <span data-scope="space-members" data-part="sub" className="hub-has-scope hub-scope-space-members hub-has-part hub-part-sub">
              <span data-scope="space-members" data-part="sub-status" className="hub-has-scope hub-scope-space-members hub-has-part hub-part-sub-status">
                {status}
              </span>
              {path !== null && (
                <span data-scope="space-members" data-part="sub-path" data-path={path} className="hub-has-scope hub-scope-space-members hub-has-part hub-part-sub-path">
                  {path === "relayed" && <TriangleAlert aria-hidden="true" size={12} />}
                  {path === "direct" ? admin.pathDirect : admin.pathRelayed}
                </span>
              )}
              {path !== null && view.rttMs !== null && (
                <span data-scope="space-members" data-part="sub-rtt" data-numeric="" className="hub-has-scope hub-scope-space-members hub-has-part hub-part-sub-rtt">
                  {admin.rtt(view.rttMs)}
                </span>
              )}
            </span>
          )}
        </span>
        <span data-scope="space-members" data-part="link" data-path={path ?? undefined} aria-hidden="true" className="hub-has-scope hub-scope-space-members hub-has-part hub-part-link">
          {view.isLocal ? (
            <b data-scope="space-members" data-part="link-you" className="hub-has-scope hub-scope-space-members hub-has-part hub-part-link-you">
              {admin.youTag}
            </b>
          ) : path !== null ? (
            <>
              {path === "relayed" && <TriangleAlert size={12} />}
              <span data-scope="space-members" data-part="link-text" className="hub-has-scope hub-scope-space-members hub-has-part hub-part-link-text">
                <b>{path === "direct" ? admin.linkDirect : admin.linkRelay}</b>
                {view.rttMs !== null && <span data-numeric="">{admin.rtt(view.rttMs)}</span>}
              </span>
            </>
          ) : null}
        </span>
        <MemberTools view={view} items={items} tabIndex={tabIndex} context={context} />
      </div>
      <HubDialog
        open={rolesShown}
        onClose={() => setRolesShown(false)}
        title={text.memberRolesLabel(view.name)}
        closeLabel={messages.common.close}
        size="sm"
        initialFocus="close"
        focusFallback={() => memberRowOf(view.accountId)}
      >
        <ScopedMemberHeldRoles roles={view.roles} />
      </HubDialog>
      {menu !== null && (
        <HubContextMenuLayer
          label={text.memberActions(view.name)}
          items={items}
          position={menu.position}
          anchor={menu.anchor}
          onClose={() => setMenu(null)}
        />
      )}
    </>
  );
});

/** A member's row wherever the list shows it now (a transfer moves it to the Owner section). */
function memberRowOf(accountId: string): HTMLElement | null {
  return document.querySelector<HTMLElement>(
    `[data-scope="space-members"][data-part="row"][data-account-id="${CSS.escape(accountId)}"]`,
  );
}

/**
 * What a row's More menu and context menu hold: Leave Space on the reader's
 * own row, else `scopedMemberMenuActions` for this member, each behind its
 * confirmation. Nothing before the reader's standing is known.
 */
export function memberMenuItems(
  view: MemberView,
  context: MemberRowContext,
  text: SpacesText,
  onViewRoles?: () => void,
): HubMenuEntry[] {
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
  }
  if (view.roles.length > 0 && onViewRoles !== undefined) {
    items.push({
      id: "viewRoles",
      label: text.memberRolesLabel(view.name),
      icon: <Tags aria-hidden="true" size={15} />,
      onSelect: onViewRoles,
    });
  }
  const gatedFrom = items.length;
  if (moderation !== null && member.isLocal && !member.isOwner && moderation.canLeave) {
    items.push({
      id: "leave",
      label: text.leaveSpace,
      tone: "danger",
      icon: <LogOut aria-hidden="true" size={15} />,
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
          icon: <UserMinus aria-hidden="true" size={15} />,
          onSelect: () => onModerate({ kind: "kick", accountId }, view.name),
        });
        break;
      case "ban":
        items.push({
          id: action,
          label: text.banMember,
          tone: "danger",
          icon: <Ban aria-hidden="true" size={15} />,
          onSelect: () => onModerate({ kind: "ban", accountId }, view.name),
        });
        break;
      case "cutUse":
        items.push({
          id: action,
          label: text.cutUse,
          tone: "danger",
          icon: <Scissors aria-hidden="true" size={15} />,
          onSelect: () => onModerate({ kind: "cutUse", accountId }, view.name),
        });
        break;
      case "appointAdmin":
        items.push({
          id: action,
          label: text.makeAdmin,
          icon: <ShieldPlus aria-hidden="true" size={15} />,
          onSelect: () => onModerate({ kind: "appointAdmin", accountId }, view.name),
        });
        break;
      case "removeAdmin":
        items.push({
          id: action,
          label: text.removeAdmin,
          tone: "danger",
          icon: <ShieldMinus aria-hidden="true" size={15} />,
          onSelect: () => onModerate({ kind: "removeAdmin", accountId }, view.name),
        });
        break;
      case "transferOwnership":
        items.push({
          id: action,
          label: text.transferOwnershipEllipsis,
          tone: "danger",
          icon: <Crown aria-hidden="true" size={15} />,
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
      return { id: action, label: text.memberMessage, icon: <MessageCircle aria-hidden="true" size={15} />, onSelect };
    case "addFriend":
      return {
        id: action,
        label: sending ? text.memberAddFriendSending : text.memberAddFriend,
        icon: <UserPlus aria-hidden="true" size={15} />,
        disabled: sending,
        onSelect,
      };
    case "removeFriend":
      return {
        id: action,
        label: text.memberRemoveFriend,
        tone: "danger",
        icon: <UserMinus aria-hidden="true" size={15} />,
        onSelect,
      };
    case "block":
      return { id: action, label: text.memberBlock, tone: "danger", icon: <Ban aria-hidden="true" size={15} />, onSelect };
    case "unblock":
      return { id: action, label: text.memberUnblock, icon: <Undo2 aria-hidden="true" size={15} />, onSelect };
  }
}

/**
 * A row's tools: Manage roles where `canManageScopedMemberRoles` allows it,
 * and More with the row's menu items (`memberMenuItems`).
 */
function MemberTools({
  view,
  items,
  tabIndex,
  context,
}: {
  view: MemberView;
  items: readonly HubMenuEntry[];
  tabIndex: number;
  context: MemberRowContext;
}) {
  const { messages } = useI18n();
  const text = messages.scopedSpaces;
  const member = view.member;
  const roles = canManageScopedMemberRoles(context.standing, member);
  if (!roles && items.length === 0) return null;
  const menuLabel = text.memberActions(view.name);
  return (
    <span data-scope="space-members" data-part="tools" className="hub-has-scope hub-scope-space-members hub-has-part hub-part-tools">
      {roles && (
        <ScopedMemberRolesControl
          spaceId={context.spaceId}
          member={member}
          name={view.name}
          rolesEntry={context.rolesEntry}
          held={context.held}
          tabIndex={tabIndex}
        />
      )}
      {items.length > 0 && (
        <HubMenu
          label={menuLabel}
          items={items}
          trigger={{
            kind: "custom",
            render: (props) => (
              <button
                {...anatomyProps("button", {
...(props),
"tabIndex": tabIndex,
"className": "hub-icon-button",
"data-scope": "icon-button",
"data-part": "root",
"data-size": "sm",
"data-tone": "neutral",
"data-member-part": "more",
"aria-label": menuLabel
})}
              >
                <span data-scope="icon-button" data-part="icon" aria-hidden="true" className="hub-has-scope hub-scope-icon-button hub-has-part hub-part-icon">
                  <MoreHorizontal size={15} />
                </span>
              </button>
            ),
          }}
        />
      )}
    </span>
  );
}
