import { MoreHorizontal, UserPlus } from "lucide-react";
import { useEffect, useRef, useState, type ReactNode } from "react";
import { defaultRangeExtractor, useVirtualizer } from "@tanstack/react-virtual";
import { useI18n } from "../i18n/I18nProvider";
import { HubAvatar } from "../shared/ui/primitive/HubAvatar";
import { HubButton, HubIconButton } from "../shared/ui/primitive/HubButton";
import { HubCheckbox } from "../shared/ui/primitive/HubCheckbox";
import { HubSearchField } from "../shared/ui/primitive/HubSearchField";
import { HubVisuallyHidden } from "../shared/ui/primitive/HubVisuallyHidden";
import { HubTooltip } from "../shared/ui/primitive/HubTooltip";
import { useLayer } from "../shared/ui/overlay/layerStack";
import { HubSkeleton } from "../shared/ui/primitive/HubSkeleton";
import type { HubMenuEntry } from "../shared/ui/primitive/HubMenu";
import { useNotFriendMark } from "../shared/ui/identity/AccountIdentity";
import type { MemberListItem, MemberView } from "../features/scopedSpaces/memberSections";
import { BotBadge } from "../features/people/BotBadge";
import { memberRolePills, RolePills } from "../features/scopedSpaces/RolePills";
import { activityText } from "../shared/presence/presenceActivity";
import { useRoleColor } from "../features/scopedSpaces/useRoleColor";
import { MobileMenuSheet } from "./MobileMenu";
import { MobileSelectionSheet } from "./MobileSelectionSheet";
import { canSelectMember } from "../features/scopedSpaces/scopedModerationPackModel";
import { useLongPress } from "./useLongPress";
import { useMobileMessagePress } from "./useMobileMessagePress";
import "./MobileMembers.css";

/** The phone list's multi-select, owned by the members panel: a long press on a member starts it. */
export interface MobileMemberSelection {
  /** Whether selecting is on. */
  active: boolean;
  /** Whether the reader may select at all (it may remove or ban). */
  canStart: boolean;
  selected: ReadonlySet<string>;
  onStart(accountId: string): void;
  onToggle(accountId: string): void;
  /** Leaves selecting; also what Escape and the back gesture do while it is the top layer. */
  onCancel(): void;
  /** Absent where the reader may not remove (or ban). */
  onRemove?: () => void;
  onBan?: () => void;
}

export function MobileMembers({ items, phase, error, query, onQuery, onRetry, onShown, onOpen, statusOf, actionsOf, onInvite, tools, notice, after, searchComplete = true, selection }: {
  items: readonly MemberListItem[]; phase: string; error: string | null; query: string; onQuery(value: string): void;
  onRetry(): void; onShown(accountIds: string[], nearEnd: boolean): void; onOpen(view: MemberView): void;
  /** A member's status line (`memberStatus`). */
  statusOf(view: MemberView): string;
  actionsOf(view: MemberView, viewRoles: () => void): HubMenuEntry[]; onInvite?: () => void; tools?: ReactNode; notice?: ReactNode; after?: ReactNode;
  searchComplete?: boolean;
  selection?: MobileMemberSelection;
}) {
  const { messages } = useI18n();
  const text = messages.scopedSpaces;
  const scroll = useRef<HTMLDivElement>(null);
  const panel = useRef<HTMLElement>(null);
  const selecting = selection?.active === true;
  // Selecting is a layer of its own: Escape and the back gesture leave it only while it is on top.
  useLayer(selecting, {
    kind: "inspector",
    element: () => panel.current,
    onDismiss: () => selection?.onCancel(),
    onEscape: () => {
      // Escape first clears a non-empty member search; only then does it leave selecting.
      const active = document.activeElement;
      if (active instanceof HTMLInputElement && active.type === "search" && active.value.length > 0) {
        return false;
      }
      selection?.onCancel();
      return true;
    },
  });
  const list = items;
  const [heldId, setHeldId] = useState<string | null>(null);
  const heldIndex = items.findIndex(item => item.kind === "row" && item.view.accountId === heldId);
  const rows = useVirtualizer({ count: list.length, getScrollElement: () => scroll.current,
    getItemKey: index => list[index]!.key, estimateSize: index => list[index]!.kind === "head" ? 40 : 56, overscan: 6,
    rangeExtractor: range => [...new Set([...defaultRangeExtractor(range), ...(heldIndex >= 0 ? [heldIndex] : [])])].sort((a, b) => a - b) });
  const visible = rows.getVirtualItems();
  const shownKey = visible.map(item => item.key).join("|");
  useEffect(() => {
    if (phase !== "ready") return;
    onShown(visible.flatMap(item => { const value = items[item.index]; return value?.kind === "row" ? [value.view.accountId] : []; }),
      visible.some(item => item.index >= items.length - 3));
  }, [shownKey, items, onShown, phase]);
  return <section ref={panel} className="mobile-members-panel" aria-label={messages.scopedSpaces.memberPanelTitle}>
    <div className="mobile-members-tools"><HubSearchField label={messages.spaceAdmin.findMember} placeholder={messages.spaceAdmin.findPlaceholder}
      value={query} onValueChange={onQuery} clearLabel={messages.spaceAdmin.findClear} />
      {tools}
      {onInvite && <HubIconButton label={messages.scopedSpaces.invitePeople} icon={<UserPlus aria-hidden="true" />} onClick={onInvite} />}</div>
    {selection !== undefined && selecting && <div className="mobile-members-select-bar">
      <span role="status" className="mobile-members-select-count">{text.selectionCount(selection.selected.size)}</span>
      {selection.onRemove && <HubButton size="sm" disabled={selection.selected.size === 0} onClick={selection.onRemove}>{text.massRemove}</HubButton>}
      {selection.onBan && <HubButton size="sm" variant="danger" disabled={selection.selected.size === 0} onClick={selection.onBan}>{text.banMember}</HubButton>}
      <HubButton size="sm" variant="ghost" onClick={selection.onCancel}>{text.selectMembersDone}</HubButton>
    </div>}
    {notice}
    {phase === "loading" ? <div role="status" aria-label={messages.scopedSpaces.memberPanelLoading} className="mobile-members-loading">{Array.from({ length: 5 }, (_, index) => <HubSkeleton key={index} shape="line" width="long" />)}</div>
      : phase === "error" ? <div role="status"><p>{error}</p><HubButton onClick={onRetry}>{messages.scopedSpaces.retry}</HubButton></div>
      : <div ref={scroll} className="mobile-members-scroll">
        <div style={{ blockSize: rows.getTotalSize(), position: "relative" }}>
          {visible.map(item => <div key={item.key} data-index={item.index} ref={rows.measureElement} style={{ position: "absolute", top: 0, insetInline: 0, transform: `translateY(${item.start}px)` }}>
            {list[item.index]!.kind === "head" ? <MemberHeading item={list[item.index]!} /> :
              <MobileMemberRow view={(list[item.index] as Extract<MemberListItem, { kind: "row" }>).view} onOpen={onOpen} statusOf={statusOf} actionsOf={actionsOf}
                onHeld={(accountId, held) => setHeldId(current => held ? accountId : current === accountId ? null : current)} selection={selection} />}
          </div>)}
        </div>
        {items.length === 0 && searchComplete && <p className="mobile-members-empty">{query.trim() ? messages.spaceAdmin.findNone : messages.scopedSpaces.memberPanelEmpty}</p>}
        {after}
      </div>}
  </section>;
}

function MemberHeading({ item }: { item: MemberListItem }) {
  const { messages } = useI18n();
  if (item.kind !== "head") return null;
  return <h3 className="mobile-members-heading">{item.role?.name ?? messages.spaceAdmin.sections[item.section as keyof typeof messages.spaceAdmin.sections]}
    <span>{item.count}</span></h3>;
}
/** One member as the desktop list draws it (test 0.0.1 #131, #145): the avatar as tall as the name's
 * line and the line under it, the member's pills there, or their status without any. */
function MobileMemberRow({ view, onOpen, statusOf, actionsOf, onHeld, selection }: { view: MemberView; onOpen(view: MemberView): void; statusOf(view: MemberView): string; actionsOf(view: MemberView, viewRoles: () => void): HubMenuEntry[]; onHeld(accountId: string, held: boolean): void; selection?: MobileMemberSelection }) {
  const { messages } = useI18n();
  const [menu, setMenu] = useState(false), [roles, setRoles] = useState(false);
  const row = useRef<HTMLDivElement>(null);
  const held = useRef(onHeld); held.current = onHeld;
  useEffect(() => { held.current(view.accountId, menu || roles); return () => held.current(view.accountId, false); }, [menu, roles, view.accountId]);
  const selecting = selection?.active === true;
  const selectable = selection !== undefined && canSelectMember(view.member);
  // Where a long press can start selecting it does that, else it keeps opening the row's menu.
  const startsSelecting = selection?.canStart === true && selectable && !selecting;
  const longPress = useLongPress(() => selection?.onStart(view.accountId), startsSelecting);
  const press = useMobileMessagePress(!selecting && !startsSelecting, true);
  const checked = selection?.selected.has(view.accountId) === true;
  const tap = () => { if (!selecting) onOpen(view); else if (selectable) selection.onToggle(view.accountId); };
  const name = view.nameKind === "id" ? messages.messages.mobileNameUnavailable : view.name;
  const named = { ...view, name };
  const notFriend = useNotFriendMark(view.accountId, view.nameKind === "member" ? view.name : null);
  const pills = memberRolePills(view, messages.scopedSpaces);
  const activity = view.activity === null ? null : activityText(view.activity, messages.presence.activity);
  const color = useRoleColor(view.look.color);
  return <><div ref={row} className="mobile-member-row" tabIndex={-1} data-scope="space-members" data-part="row" data-account-id={view.accountId} data-actions-open={menu || roles || undefined}
    data-selecting={selecting || undefined} {...longPress}>
    {selecting && <HubCheckbox checked={checked} disabled={!selectable} onCheckedChange={() => selection.onToggle(view.accountId)}
      label={<HubVisuallyHidden>{messages.scopedSpaces.selectMemberLabel(name)}</HubVisuallyHidden>} />}
    <button type="button" className="mobile-member-avatar" aria-label={messages.messages.openProfile(name)} onClick={tap}>
      <HubAvatar seed={view.accountId} name={name} size="lg" standalone={false} presence={view.presence === "online" ? "online" : view.presence === "offline" ? "offline" : undefined} />
    </button>
    <div className="mobile-member-copy">
    <span className="mobile-member-line">
      <button type="button" className="mobile-member-primary" {...press} onClick={tap}
        onContextMenu={event => { event.preventDefault(); setMenu(true); }} onKeyDown={event => {
          if (event.key === "ContextMenu" || event.shiftKey && event.key === "F10") { event.preventDefault(); setMenu(true); }
        }}>
        <span className="mobile-member-name" style={{ color }}>{name}</span>{view.member.automated && <BotBadge ai={view.member.aiOperated === true} />}{notFriend}
      </button>
    </span>
    {activity !== null ? (
      <span className="mobile-member-sub">
        <HubTooltip kind="truncation" content={activity} revealOnPress><span className="mobile-member-status mobile-member-activity">{activity}</span></HubTooltip>
        {pills.length > 0 && <RolePills pills={pills} moreLabel={messages.scopedSpaces.moreRoles} tabIndex={0} />}
      </span>
    ) : pills.length > 0
      ? <RolePills pills={pills} moreLabel={messages.scopedSpaces.moreRoles} tabIndex={0} />
      : <span className="mobile-member-status">{statusOf(view)}</span>}
    </div>
    <HubIconButton label={messages.scopedSpaces.memberActions(name)} icon={<MoreHorizontal aria-hidden="true" />} onClick={() => setMenu(true)} />
  </div>
    {menu && <MobileMenuSheet label={messages.scopedSpaces.memberActions(name)} opener={row.current} items={[
      { id: "profile", label: messages.messages.profileEyebrow, onSelect: () => onOpen(view) }, ...actionsOf(named, () => setRoles(true)),
    ]} onClose={() => setMenu(false)} />}
    {roles && <MobileSelectionSheet id={`member-roles-${view.accountId}`} label={messages.scopedSpaces.memberRolesLabel(name)} opener={row.current} onClose={() => setRoles(false)}>
      <ul className="mobile-member-roles">{view.roles.map(role => <li key={role.roleId}>{role.name}</li>)}</ul>
    </MobileSelectionSheet>}
  </>;
}
