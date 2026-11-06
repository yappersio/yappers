import { HubTooltip } from "../../shared/ui/primitive/HubTooltip";
import { memberMenuItems, type MemberRowContext } from "./memberRowActions";
export type { MemberRowContext } from "./memberRowActions";
import { personPresenceLabel, shortLastSeen } from "../../shared/presence/personPresence";
import { isMobileRuntime } from "../../shared/platform/mobileRuntime";
import { MobileMemberRoles } from "../../mobile/MobileMemberRoles";
import { usePersonPresenceLookup } from "../../shared/presence/contactPresenceStore";
import { anatomyProps } from "../../shared/ui/anatomy";
import { useNotFriendMark } from "../../shared/ui/identity/AccountIdentity";
import { MoreHorizontal } from "lucide-react";
import { memo, useCallback, useState, type CSSProperties, type KeyboardEvent, type MouseEvent } from "react";

import { useI18n } from "../../i18n/I18nProvider";
import type { MessageCatalog } from "../../i18n/types";
import { HubDialog } from "../../shared/ui/overlay/HubDialog";
import { HubAvatar } from "../../shared/ui/primitive/HubAvatar";
import {
  HubContextMenuLayer,
  HubMenu,
  type ContextMenuPosition,
  type HubMenuEntry,
} from "../../shared/ui/primitive/HubMenu";

import { ScopedMemberHeldRoles, ScopedMemberRolesControl } from "./ScopedMemberRolesControl";
import { ScopedRoleBadge, roleNameStyle } from "./ScopedRoleName";
import { useRoleColor } from "./useRoleColor";
import type { MemberView } from "./memberSections";
import { canManageScopedMemberRoles } from "./scopedRoleModel";
import { openPersonProfile } from "../profile/PersonProfileModal";

/** Whether a key on a member row opens its context menu: the Menu key, or Shift+F10. */
export function opensContextMenu(key: string, shiftKey: boolean): boolean {
  return key === "ContextMenu" || (shiftKey && key === "F10");
}

/**
 * One member in the members panel (design-system 10.4; test 0.0.1 #131): the
 * avatar with its presence dot, as tall as the two lines beside it; the name
 * as the panel knows it with the member's standing inline after it (Owner,
 * Admin, else their first role); one muted line saying what presence proved
 * (this device, online, when they were last seen), "(you)" on the reader's
 * own row, with this device's path and round trip in its tooltip; and the
 * row's tools: Manage roles and More (remove, ban, Admin, the owner's Transfer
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
  /** The avatar's side, px: the height of the row's two text lines together. */
  avatar: number;
  tabbable: boolean;
  context: MemberRowContext;
  /** The windowed list's placement from its top; in flow without one. */
  offset?: number;
}) {
  const { messages, localeTag } = useI18n();
  const text = messages.scopedSpaces;
  const admin = messages.spaceAdmin;
  const presenceOf = usePersonPresenceLookup(context.readerAccountId);
  // A friend's name on someone who is not that friend (owner, 2026-10-24).
  const notFriend = useNotFriendMark(view.accountId, view.nameKind === "member" ? view.name : null);
  const register = context.register;
  const ref = useCallback((element: HTMLElement | null) => register(itemKey, element), [itemKey, register]);
  const [menu, setMenu] = useState<{
    position: ContextMenuPosition;
    anchor: HTMLElement | null;
  } | null>(null);
  const [rolesShown, setRolesShown] = useState(false);
  const items = memberMenuItems(view, context, messages, () => setRolesShown(true));
  // An offline member's name is dimmed like the rest of the row, so it wears no role colour.
  const nameColor = useRoleColor(view.presence === "offline" ? null : view.look.color);
  const tag = view.isOwner
    ? { kind: "owner", label: text.ownerBadge }
    : view.isAdmin
      ? { kind: "admin", label: text.adminBadge }
      : null;

  const { status, detail: statusDetail } = memberStatus(view, context, presenceOf, localeTag, admin);

  const path = view.path === "direct" || view.path === "relayed" ? view.path : null;
  const tabIndex = tabbable ? 0 : -1;

  function openMenuFromPointer(event: MouseEvent<HTMLElement>) {
    if (!(event.target instanceof Node) || !event.currentTarget.contains(event.target)) return;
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
        onContextMenu={openMenuFromPointer}
        onKeyDown={openMenuFromKeyboard}
        onClick={(event) => {
          // Portalled role controls bubble through the React row, but do not
          // belong to its DOM. They must not open a profile behind the popover.
          if (!(event.target instanceof Node) || !event.currentTarget.contains(event.target)) return;
          // The row's own buttons (More, the extra roles) act on their own.
          if (event.target instanceof Element && event.target.closest("button") !== null) return;
          openPersonProfile(view.accountId);
        }}
        data-focus-origin="person-profile-trigger"
        style={{
          ...({ "--member-avatar": `${avatar}px` } as CSSProperties),
          ...(offset === undefined
            ? { height }
            : { position: "absolute", top: 0, insetInline: 0, height, transform: `translateY(${offset}px)` }),
        }} className="hub-has-scope hub-scope-space-members hub-has-part hub-part-row"
      >
        <span data-scope="space-members" data-part="avatar" className="hub-has-scope hub-scope-space-members hub-has-part hub-part-avatar">
          <HubAvatar seed={view.accountId} name={view.name} size="lg" standalone={false} />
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
              data-user-text=""
              style={roleNameStyle(nameColor)} className="hub-has-scope hub-scope-space-members hub-has-part hub-part-name-text"
            >
              {view.name}
            </span>
            {notFriend}
            {view.look.badge !== null && view.look.badgeRoleName !== null && (
              <ScopedRoleBadge
                badge={view.look.badge}
                roleName={view.look.badgeRoleName}
                color={nameColor}
              />
            )}
            {(tag !== null || view.roles.length > 0 || view.mirror === true) && (
              <MobileMemberRoles data-scope="space-members" data-part="role-chips" className="hub-has-scope hub-scope-space-members hub-has-part hub-part-role-chips">
                {tag !== null && (
                  <span data-scope="space-members" data-part="role-chip" data-role={tag.kind} className="hub-has-scope hub-scope-space-members hub-has-part hub-part-role-chip">
                    {tag.label}
                  </span>
                )}
                {view.mirror === true && (
                  <HubTooltip kind="description" content={text.mirrorBadgeHelp}><span data-scope="space-members" data-part="role-chip" data-role="role" className="hub-has-scope hub-scope-space-members hub-has-part hub-part-role-chip">
                    {text.mirrorBadge}
                  </span></HubTooltip>
                )}
                {(isMobileRuntime() ? view.roles : view.roles.slice(0, 1)).map((role) => (
                  <span
                    key={role.roleId}
                    data-scope="space-members"
                    data-part="role-chip"
                    data-role="role"
                    data-user-text=""
                    className="hub-has-scope hub-scope-space-members hub-has-part hub-part-role-chip"
                  >
                    {role.name}
                  </span>
                ))}
                {(isMobileRuntime() ? view.roles.length > 0 : view.roles.length > 1) && (
                  <button
                    type="button"
                    data-scope="space-members"
                    data-part="role-more"
                    aria-label={text.memberRolesLabel(view.name)}
                    tabIndex={tabIndex}
                    onClick={() => setRolesShown(true)} className="hub-has-scope hub-scope-space-members hub-has-part hub-part-role-more"
                  >
                    +{isMobileRuntime() ? view.roles.length : view.roles.length - 1}
                  </button>
                )}
              </MobileMemberRoles>
            )}
          </span>
          <HubTooltip kind="description" content={[
            statusDetail ?? status,
            path === null ? null : path === "direct" ? admin.pathDirect : admin.pathRelayed,
            path !== null && view.rttMs !== null ? admin.rtt(view.rttMs) : null,
          ].filter(Boolean).join(" · ")}>
            <span data-scope="space-members" data-part="sub" className="hub-has-scope hub-scope-space-members hub-has-part hub-part-sub">
              <span data-scope="space-members" data-part="sub-status" className="hub-has-scope hub-scope-space-members hub-has-part hub-part-sub-status">
                {status}
              </span>
              {view.isLocal && (
                <span data-scope="space-members" data-part="you" className="hub-has-scope hub-scope-space-members hub-has-part hub-part-you">
                  {admin.youSuffix}
                </span>
              )}
            </span>
          </HubTooltip>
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

/**
 * A member's status line: this device on the reader's own row, else what presence proved (a
 * friend's own status first). Under the "Offline" heading an offline row says only when it was
 * last seen, short; the full time is its `detail`, for the tooltip (test 0.0.1 #28).
 */
export function memberStatus(
  view: MemberView,
  context: Pick<MemberRowContext, "hidingSelf" | "nowMs" | "relationOf">,
  presenceOf: ReturnType<typeof usePersonPresenceLookup>,
  localeTag: string,
  admin: MessageCatalog["spaceAdmin"],
): { status: string; detail: string | null } {
  if (view.isLocal) {
    return { status: context.hidingSelf ? admin.thisDeviceHidden : admin.thisDevice, detail: null };
  }
  const friend = context.relationOf(view.accountId) === "accepted" ? presenceOf(view.accountId) : null;
  const scoped = view.presence === "unknown" ? null : { state: view.presence, hidden: false, lastSeenMs: view.lastSeenMs };
  const evidence = friend?.presence !== null && friend?.presence !== undefined && friend.presence.state !== "unknown" ? friend.presence : scoped;
  if (evidence === null) return { status: "", detail: null };
  const shown = personPresenceLabel(evidence, friend?.chosenStatus ?? null, context.nowMs, localeTag, admin);
  if (shown.dot !== "offline") return { status: shown.label, detail: null };
  const seenMs = evidence.hidden ? null : evidence.lastSeenMs;
  const short = shortLastSeen(context.nowMs, seenMs, localeTag, admin.lastSeenNowShort);
  return {
    status: short ?? "",
    detail: short !== null && seenMs !== null ? admin.lastSeen(
      new Intl.DateTimeFormat(localeTag, { dateStyle: "medium", timeStyle: "short" }).format(seenMs)) : null,
  };
}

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
