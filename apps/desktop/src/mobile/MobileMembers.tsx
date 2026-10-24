import { MoreHorizontal, UserPlus } from "lucide-react";
import { useEffect, useMemo, useRef, useState, type ReactNode } from "react";
import { useStore } from "zustand";
import { defaultRangeExtractor, useVirtualizer } from "@tanstack/react-virtual";
import { useI18n } from "../i18n/I18nProvider";
import { appliedAppearanceStore } from "../shared/theme/applyAppearance";
import { HubAvatar } from "../shared/ui/primitive/HubAvatar";
import { HubButton, HubIconButton } from "../shared/ui/primitive/HubButton";
import { HubSearchField } from "../shared/ui/primitive/HubSearchField";
import { HubSkeleton } from "../shared/ui/primitive/HubSkeleton";
import type { HubMenuEntry } from "../shared/ui/primitive/HubMenu";
import { AccountIdentity, useNotFriendMark } from "../shared/ui/identity/AccountIdentity";
import type { MemberListItem, MemberView } from "../features/scopedSpaces/memberSections";
import { readableRoleColor } from "../features/scopedSpaces/roleColor";
import { MobileMenuSheet } from "./MobileMenu";
import { MobileSelectionSheet } from "./MobileSelectionSheet";
import { useMobileMessagePress } from "./useMobileMessagePress";
import "./MobileMembers.css";

type BanView = { accountId: string; name: string; known: boolean };
type MobileMemberItem = MemberListItem | { kind: "ban-head"; key: string } | { kind: "ban-row"; key: string; ban: BanView };
export function MobileMembers({ items, bans = [], onUnban, phase, error, query, onQuery, onRetry, onShown, onOpen, actionsOf, onInvite, notice, after, searchComplete = true }: {
  items: readonly MemberListItem[]; phase: string; error: string | null; query: string; onQuery(value: string): void;
  onRetry(): void; onShown(accountIds: string[], nearEnd: boolean): void; onOpen(view: MemberView): void;
  actionsOf(view: MemberView, viewRoles: () => void): HubMenuEntry[]; onInvite?: () => void; notice?: ReactNode; after?: ReactNode;
  bans?: readonly BanView[]; onUnban?(accountId: string): Promise<{ ok: true } | { ok: false; errorCode: string }>;
  searchComplete?: boolean;
}) {
  const { messages } = useI18n();
  const scroll = useRef<HTMLDivElement>(null);
  const list = useMemo<MobileMemberItem[]>(() => [...items, ...(bans.length > 0 ? [{ kind: "ban-head" as const, key: "ban-head" },
    ...bans.map(ban => ({ kind: "ban-row" as const, key: `ban-${ban.accountId}`, ban }))] : [])], [items, bans]);
  const [heldId, setHeldId] = useState<string | null>(null);
  const heldIndex = items.findIndex(item => item.kind === "row" && item.view.accountId === heldId);
  const rows = useVirtualizer({ count: list.length, getScrollElement: () => scroll.current,
    getItemKey: index => list[index]!.key, estimateSize: index => list[index]!.kind === "head" || list[index]!.kind === "ban-head" ? 40 : 80, overscan: 6,
    rangeExtractor: range => [...new Set([...defaultRangeExtractor(range), ...(heldIndex >= 0 ? [heldIndex] : [])])].sort((a, b) => a - b) });
  const visible = rows.getVirtualItems();
  const shownKey = visible.map(item => item.key).join("|");
  useEffect(() => {
    if (phase !== "ready") return;
    onShown(visible.flatMap(item => { const value = items[item.index]; return value?.kind === "row" ? [value.view.accountId] : []; }),
      visible.some(item => item.index >= items.length - 3));
  }, [shownKey, items, onShown, phase]);
  return <section className="mobile-members-panel" aria-label={messages.scopedSpaces.memberPanelTitle}>
    <div className="mobile-members-tools"><HubSearchField label={messages.spaceAdmin.findMember} placeholder={messages.spaceAdmin.findPlaceholder}
      value={query} onValueChange={onQuery} clearLabel={messages.spaceAdmin.findClear} />
      {onInvite && <HubIconButton label={messages.scopedSpaces.invitePeople} icon={<UserPlus aria-hidden="true" />} onClick={onInvite} />}</div>
    {notice}
    {phase === "loading" ? <div role="status" aria-label={messages.scopedSpaces.memberPanelLoading} className="mobile-members-loading">{Array.from({ length: 5 }, (_, index) => <HubSkeleton key={index} shape="line" width="long" />)}</div>
      : phase === "error" ? <div role="status"><p>{error}</p><HubButton onClick={onRetry}>{messages.scopedSpaces.retry}</HubButton></div>
      : <div ref={scroll} className="mobile-members-scroll">
        <div style={{ blockSize: rows.getTotalSize(), position: "relative" }}>
          {visible.map(item => <div key={item.key} data-index={item.index} ref={rows.measureElement} style={{ position: "absolute", top: 0, insetInline: 0, transform: `translateY(${item.start}px)` }}>
            {list[item.index]!.kind === "head" ? <MemberHeading item={list[item.index] as MemberListItem} /> : list[item.index]!.kind === "row" ?
              <MobileMemberRow view={(list[item.index] as Extract<MemberListItem, { kind: "row" }>).view} onOpen={onOpen} actionsOf={actionsOf}
                onHeld={(accountId, held) => setHeldId(current => held ? accountId : current === accountId ? null : current)} /> :
              list[item.index]!.kind === "ban-head" ? <h3 className="mobile-members-heading">{messages.scopedSpaces.bannedHeading}</h3> :
              <MobileBannedRow ban={(list[item.index] as Extract<MobileMemberItem, { kind: "ban-row" }>).ban} onUnban={onUnban} />}
          </div>)}
        </div>
        {items.length === 0 && searchComplete && <p className="mobile-members-empty">{query.trim() ? messages.spaceAdmin.findNone : messages.scopedSpaces.memberPanelEmpty}</p>}
        {after}
      </div>}
  </section>;
}

function MobileBannedRow({ ban, onUnban }: { ban: BanView; onUnban?: (accountId: string) => Promise<{ ok: true } | { ok: false; errorCode: string }> }) {
  const { messages } = useI18n();
  const [busy, setBusy] = useState(false), [error, setError] = useState<string | null>(null);
  const generation = useRef(0);
  useEffect(() => () => { ++generation.current; }, [ban.accountId]);
  async function run() {
    if (busy || !onUnban) return;
    const ticket = ++generation.current; setBusy(true); setError(null);
    const result = await onUnban(ban.accountId);
    if (generation.current !== ticket) return;
    setBusy(false); if (!result.ok) setError(messages.scopedSpaces.errorMessage(result.errorCode));
  }
  return <div className="mobile-banned-row"><HubAvatar seed={ban.accountId} name={ban.known ? ban.name : ""} size="lg" standalone={false} />
    <span><span className="mobile-member-name">{ban.name}</span>{error && <span role="alert">{error}</span>}</span>
    <HubButton variant="secondary" busy={busy} disabled={!onUnban} onClick={() => void run()}>{messages.scopedSpaces.unbanMember}</HubButton>
    <AccountIdentity accountId={ban.accountId} />
  </div>;
}

function MemberHeading({ item }: { item: MemberListItem }) {
  const { messages } = useI18n();
  if (item.kind !== "head") return null;
  return <h3 className="mobile-members-heading">{item.role?.name ?? messages.spaceAdmin.sections[item.section as keyof typeof messages.spaceAdmin.sections]}
    <span>{item.count}</span></h3>;
}
function MobileMemberRow({ view, onOpen, actionsOf, onHeld }: { view: MemberView; onOpen(view: MemberView): void; actionsOf(view: MemberView, viewRoles: () => void): HubMenuEntry[]; onHeld(accountId: string, held: boolean): void }) {
  const { messages } = useI18n();
  const look = useStore(appliedAppearanceStore, state => state.effective.look);
  const [menu, setMenu] = useState(false), [roles, setRoles] = useState(false);
  const row = useRef<HTMLDivElement>(null);
  const held = useRef(onHeld); held.current = onHeld;
  useEffect(() => { held.current(view.accountId, menu || roles); return () => held.current(view.accountId, false); }, [menu, roles, view.accountId]);
  const press = useMobileMessagePress(true, true);
  const name = view.nameKind === "id" ? messages.messages.mobileNameUnavailable : view.name;
  const named = { ...view, name };
  const notFriend = useNotFriendMark(view.accountId, view.nameKind === "member" ? view.name : null);
  const role = view.isOwner ? messages.scopedSpaces.ownerBadge : view.isAdmin ? messages.scopedSpaces.adminBadge : view.roles[0]?.name;
  const additional = view.isOwner || view.isAdmin ? view.roles.length : Math.max(0, view.roles.length - 1);
  const color = view.look.color == null ? undefined : readableRoleColor(view.look.color, look);
  return <><div ref={row} className="mobile-member-row" tabIndex={-1} data-scope="space-members" data-part="row" data-account-id={view.accountId} data-actions-open={menu || roles || undefined}>
    <button type="button" className="mobile-member-avatar" aria-label={messages.messages.openProfile(name)} onClick={() => onOpen(view)}>
      <HubAvatar seed={view.accountId} name={name} size="lg" standalone={false} presence={view.presence === "online" ? "online" : view.presence === "offline" ? "offline" : undefined} />
    </button>
    <div className="mobile-member-copy">
    <button type="button" className="mobile-member-primary" {...press} onClick={() => onOpen(view)}
      onContextMenu={event => { event.preventDefault(); setMenu(true); }} onKeyDown={event => {
        if (event.key === "ContextMenu" || event.shiftKey && event.key === "F10") { event.preventDefault(); setMenu(true); }
      }}>
      <span className="mobile-member-name" style={{ color }}>{name}</span>{notFriend}
    </button>
    {role && <span className="mobile-member-role-line"><span className="mobile-member-role">{role}</span>
      {additional > 0 && <span className="mobile-member-more-slot"><button type="button" className="mobile-member-role-more"
        aria-label={messages.scopedSpaces.memberRolesLabel(name)} onClick={() => setRoles(true)}><span className="mobile-member-role">+{additional}</span></button></span>}
    </span>}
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
