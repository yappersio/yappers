import { createMemberPersonPresenceProjection } from "./memberPersonPresence";
import { MobileMembers } from "../../mobile/MobileMembers";
import { memberMenuItems } from "./memberRowActions";
import { openPersonProfile } from "../profile/PersonProfileModal";
import { usePersonPresenceLookup } from "../../shared/presence/contactPresenceStore";
import {
  ChevronDown,
  ListChecks,
  RefreshCw,
  Search,
  TriangleAlert,
  UserPlus,
  Waypoints,
  Zap,
} from "lucide-react";
import { CloseIcon } from "../../shared/ui/icons/HubIcons";
import { useCallback, useEffect, useId, useMemo, useRef, useState, type ReactNode } from "react";
import { createPortal } from "react-dom";
import { useStore } from "zustand";

import { useContextTrailingHost } from "../../app/shell/contextLeading";
import { useSpacePresence } from "../../app/shell/spacePresence";
import type { AppSnapshot, ContactSnapshot } from "../../bridge/backend";
import type { ScopedPermission } from "../../bridge/scopedRolesBridge";
import {
  SCOPED_MEMBER_CARDS_PER_REQUEST,
  scopedRequestMemberCards,
  type ScopedSpaceMember,
} from "../../bridge/scopedSpacesBridge";
import { useI18n } from "../../i18n/I18nProvider";
import type { MessageCatalog } from "../../i18n/types";
import { isMobileRuntime } from "../../shared/platform/mobileRuntime";
import { appliedAppearanceStore } from "../../shared/theme/applyAppearance";
import { useDecor } from "../../shared/theme/decorSlots";
import { getThemePack } from "../../shared/theme/packRegistry";
import type { MemberPanelTrait } from "../../shared/theme/themePack";
import { HubAvatar } from "../../shared/ui/primitive/HubAvatar";
import { HubButton, HubIconButton } from "../../shared/ui/primitive/HubButton";
import { HubCallout } from "../../shared/ui/primitive/HubCallout";
import { HubEmptyState } from "../../shared/ui/primitive/HubEmptyState";
import { HubSearchField } from "../../shared/ui/primitive/HubSearchField";
import { HubSkeleton } from "../../shared/ui/primitive/HubSkeleton";
import { HubTooltip } from "../../shared/ui/primitive/HubTooltip";
import { useLayer } from "../../shared/ui/overlay/layerStack";
import { useCanonicalStore } from "../../state/canonical/canonicalStore";

import { ScopedInviteDialog } from "./ScopedInviteDialog";
import { memberStatus, useMinuteNow, type MemberRowContext } from "./ScopedMemberRow";
import { ScopedMemberSections } from "./ScopedMemberSections";
import { useScopedModeration } from "./ScopedModerationDialog";
import { useScopedOwnershipOffer } from "./ScopedOwnershipOffer";
import { ScopedRoleBadge } from "./ScopedRoleName";
import { useRoleColor } from "./useRoleColor";
import { useMemberRelation, type MemberRelation } from "./memberRelation";
import {
  EMPTY_MEMBER_SELECTION,
  canSelectMember,
  pruneMemberSelection,
  timeoutsByAccount,
  toggleMemberSelection,
} from "./scopedModerationPackModel";
import { useScopedMassDeny } from "./useScopedMassDeny";
import {
  createMemberViewCache,
  mergeMemberSearch,
  memberListItems,
  memberSections,
  memberTally,
  type MemberHeadItem,
  type MemberMetrics,
  type MemberTally,
  type MemberView,
} from "./memberSections";
import { PEER_MAP_SELF_NODE } from "./peerLinkMap";
import type { ScopedLocalStanding } from "./scopedRoleModel";
import { scopedSpaceCapabilities } from "./scopedSpaceCapabilities";
import { fetchScopedSpaceMembers, loadMoreScopedSpaceMembers } from "./scopedSpaceQueries";
import { SCOPED_SPACE_LIST_KEY } from "./scopedSpaceQueryRuntime";
import { scopedSpaceQueryStore, useScopedSpaceQuery, type ScopedQueryEntry } from "./scopedSpaceQueryStore";
import { scopedListPhase } from "./scopedSpaceViewModel";
import { scopedMemberNames, type ScopedAuthorNaming } from "./scopedTimelineAdapter";
import { usePeerLinkMap } from "./usePeerLinkMap";
import { usePeersPending } from "./usePeersPending";
import { voiceDeviceCode } from "./voiceStageModel";
import { ScopedJoinRequestsNotice } from "./ScopedJoinRequestsSheet";import { useMemberSearch } from "./useMemberSearch";

import { rememberScopedMemberOnScreen, useScopedMemberPaging } from "./scopedMemberPaging";

const NO_CONTACTS: readonly ContactSnapshot[] = [];
const NO_MEMBERS: readonly ScopedSpaceMember[] = [];
/** Skeleton rows while the member list loads. */
const SKELETON_ROWS = 6;
/** Faces on Open Sky's offline card. */
const OFFLINE_FACES = 3;

/** The Space id as Aperture prints it: its first twelve characters in groups of four. */
function spaceIdGroups(spaceId: string): string {
  return (spaceId.slice(0, 12).toUpperCase().match(/.{1,4}/g) ?? []).join(" ");
}

function pad2(count: number): string {
  return String(count).padStart(2, "0");
}

/**
 * A Space's members in the context column beside a text channel
 * (design-system 10.4, plan 7.10), drawn as the applied experience's
 * concept's `memberPanel` trait draws it. Names are friends' display names, "You"
 * (or the reader's own name) and otherwise the account id's 12-character
 * prefix; presence (online, last seen, the reader's own opt-out) comes from
 * `useSpacePresence`, and a path or a round trip shows only for a member
 * this device holds a live session with; the reader's own row is online
 * while this device runs and shares its status (`memberViews`). Night Transit
 * and Relay show a Peers panel: the pack's `LinkMap` of the members online
 * (`peerLinkMap`, over the same views as the rows), and Night Transit's
 * service card (`ContextCard`) at the foot. Relay's "Waiting
 * for peers" note reads the same views as the rows (no member but the reader
 * is online) and shows only after that has held for
 * `PEERS_PENDING_DELAY_MS` (`usePeersPending`).
 *
 * The rows (`ScopedMemberSections`) window above `LIST_ANIMATE_MAX`. A row's
 * tools follow ADR 0055 plan slices S36a and S36b: Manage roles, and More
 * with every reader's person actions (Message, Add friend, Block or
 * Unblock, `memberRelation.ts`), then remove, ban, the owner's Admin changes
 * and ownership transfer, or
 * Leave Space on the reader's own row, each behind its confirmation
 * (`useScopedModeration`, `useScopedOwnershipOffer`), also as the row's
 * context menu;
 * nothing before the reader's standing is known. An account that may unban
 * sees the banned list after the members; an account that may invite (the
 * `invite` permission, test round 1, T29c) invites from the header
 * (`InviteButton`, which opens `ScopedInviteDialog`) where the concept draws
 * that action, else from Space settings' Invite entry of the Space menu.
 */
export function ScopedMemberPanel({
  spaceId,
  isOwner,
  isAdmin,
  permissions,
  entry,
  moderationEntry,
  rolesEntry,
  contacts,
  onSnapshot,
  onClose,
}: {
  spaceId: string;
  isOwner: boolean;
  /** The Space summary's authoritative Admin standing, never inferred from the loaded member pages. */
  isAdmin: boolean;
  permissions: readonly ScopedPermission[];
  entry: ScopedQueryEntry | null;
  moderationEntry: ScopedQueryEntry | null;
  rolesEntry: ScopedQueryEntry | null;
  contacts: readonly ContactSnapshot[];
  onSnapshot(snapshot: AppSnapshot): void;
  onClose(): void;
}) {
  const { messages, localeTag } = useI18n();
  const text = messages.scopedSpaces;
  const admin = messages.spaceAdmin;
  const effective = useStore(appliedAppearanceStore, (state) => state.effective);
  const experience = effective.experience;
  const mobile = isMobileRuntime();
  const dialect = getThemePack(experience).memberPanel;
  const metrics = dialect.metrics;
  const accountId = useCanonicalStore((state) =>
    state.loadState.kind === "ready" && state.loadState.snapshot.account.state === "ready"
      ? state.loadState.snapshot.account.accountId
      : "",
  );
  const localName = useCanonicalStore((state) =>
    state.loadState.kind === "ready" && state.loadState.snapshot.account.state === "ready"
      ? (state.loadState.snapshot.account.profile?.displayName ?? null)
      : null,
  );
  const presence = useSpacePresence(accountId, spaceId);
  const list = useScopedSpaceQuery(accountId, SCOPED_SPACE_LIST_KEY);
  const spaces = list?.kind === "spaceList" ? list.spaces : null;
  const spaceName = spaces?.find((space) => space.spaceId === spaceId)?.name ?? "";
  const moderate = useScopedModeration(spaceId);
  const massDeny = useScopedMassDeny(spaceId);
  const transfer = useScopedOwnershipOffer(spaceId, spaceName);
  // P-PRESENCE-SCALE section 3: the rows on screen ask for their members' newer cards, once each
  // while the panel shows this Space, and the list's end loads the next page of members.
  const askedCards = useRef(new Set<string>());
  useEffect(() => {
    askedCards.current = new Set();
  }, [spaceId]);
  const [expanded, setExpanded] = useState(false);
  const [meshOpen, setMeshOpen] = useState(false);
  const [finding, setFinding] = useState(false);
  const [query, setQuery] = useState("");
  const [mobileInviteOpen, setMobileInviteOpen] = useState(false);
  const [selectMode, setSelectMode] = useState(false);
  const [selection, setSelection] = useState(EMPTY_MEMBER_SELECTION);
  const panelRef = useRef<HTMLElement>(null);
  const trailing = useContextTrailingHost();

  const data = entry?.kind === "members" ? entry : null;
  const searching = (mobile || finding) && query.trim() !== "";
  const search = useMemberSearch(accountId, spaceId, searching ? query : "", text.searchMembersFailed);
  const loadedMembers = data?.members ?? NO_MEMBERS;
  const paging = useScopedMemberPaging(spaceId);
  const members = useMemo(() => searching ? [...new Map([...loadedMembers, ...search.members]
    .map(member => [member.accountId, member])).values()] : loadedMembers, [loadedMembers, searching, search.members]);
  const onShown = useCallback(
    (accountIds: string[], nearEnd: boolean) => {
      rememberScopedMemberOnScreen(spaceId, accountIds[0] ?? null);
      const wanted = accountIds.filter((id) => id !== accountId && !askedCards.current.has(id));
      for (let at = 0; at < wanted.length; at += SCOPED_MEMBER_CARDS_PER_REQUEST) {
        const chunk = wanted.slice(at, at + SCOPED_MEMBER_CARDS_PER_REQUEST);
        for (const id of chunk) askedCards.current.add(id);
        void scopedRequestMemberCards(spaceId, chunk).catch(() => {
          for (const id of chunk) askedCards.current.delete(id);
        });
      }
      if (nearEnd) {
        if (searching) search.more();
        else void loadMoreScopedSpaceMembers(scopedSpaceQueryStore, spaceId);
      }
    },
    [accountId, spaceId, searching, search.more],
  );
  const moderationData = moderationEntry?.kind === "moderation" ? moderationEntry : null;
  // The standing the backend reports, held to the permissions this view acts on: a Space that
  // needs an update offers none of its management (`usableScopedPermissions`).
  const reported = moderationData?.moderation ?? null;
  const moderation = useMemo(
    () =>
      reported === null
        ? null
        : {
            ...reported,
            canKick: reported.canKick && permissions.includes("kick"),
            canBan: reported.canBan && permissions.includes("ban"),
            canUnban: reported.canUnban && permissions.includes("unban"),
            canPurge: reported.canPurge && permissions.includes("delete_others_messages"),
            canTimeOut: reported.canTimeOut && permissions.includes("moderate_members"),
            canSetJoinGuard: reported.canSetJoinGuard && permissions.includes("manage_space"),
          },
    [permissions, reported],
  );
  const timeouts = useMemo(() => timeoutsByAccount(reported?.timedOut ?? []), [reported]);
  const canSelect = moderation !== null && (moderation.canKick || moderation.canBan);
  const selecting = selectMode && canSelect;
  // The desktop select mode is a layer too (the phone list has its own): Escape leaves it.
  useLayer(selecting && !mobile, {
    kind: "inspector",
    element: () => panelRef.current,
    onDismiss: () => setSelectMode(false),
  });
  const roles = useMemo(() => (rolesEntry?.kind === "roles" ? rolesEntry.roles : []), [rolesEntry]);
  const friends = contacts.length > 0 ? contacts : NO_CONTACTS;
  const memberNames = useMemo(() => scopedMemberNames(members), [members]);
  const naming = useMemo<ScopedAuthorNaming>(
    () => ({
      localAccountId: accountId,
      localName,
      youLabel: text.authorYou,
      contacts: friends,
      memberNames,
    }),
    [accountId, friends, localName, memberNames, text.authorYou],
  );

  const viewsOf = useMemo(() => createMemberViewCache(), []);
  const personPresenceOf = usePersonPresenceLookup(accountId);
  const projectPeoplePresence = useMemo(() => createMemberPersonPresenceProjection(), []);
  // F5: a presence answer that changes nothing visible re-sorts and re-renders nothing.
  const presenceKey = useMemo(
    () => presence === null ? "" : `${presence.sharing}:` + presence.members
      .map((member) => `${member.accountId}:${member.online ? 1 : 0}:${member.lastSeenMs ?? ""}:${member.mirror ? 1 : 0}:${member.activity === undefined ? "" : `${member.activity.kind}:${member.activity.name}:${member.activity.startedAtMs ?? ""}`}`)
      .sort().join("|"),
    [presence],
  );
  const presenceRef = useRef(presence);
  presenceRef.current = presence;
  const allViews = useMemo(
    () =>
      projectPeoplePresence(viewsOf(members, presenceRef.current, naming, roles), personPresenceOf.people),
    [members, naming, presenceKey, roles, viewsOf, personPresenceOf, projectPeoplePresence],
  );
  const loadedIds = useMemo(() => new Set(loadedMembers.map(member => member.accountId)), [loadedMembers]);
  const indexedIds = useMemo(() => new Set(search.members.map(member => member.accountId)), [search.members]);
  const fullViews = useMemo(() => allViews.filter(view => loadedIds.has(view.accountId)), [allViews, loadedIds]);
  const views = useMemo(() => searching ? mergeMemberSearch(fullViews,
    allViews.filter(view => indexedIds.has(view.accountId)), query) : fullViews, [allViews, fullViews, indexedIds, query, searching]);
  const normalPhase = scopedListPhase(entry, loadedMembers.length);
  const phase = searching ? (search.loading && views.length === 0 ? "loading" : "ready") : normalPhase;
  const tally = useMemo(() => ({ ...memberTally(fullViews), total: paging?.total ?? fullViews.length }), [fullViews, paging?.total]);
  const showPeersNote = usePeersPending(fullViews);
  const collapsed = dialect.collapsible && !expanded && tally.online !== null;
  const items = useMemo(() => {
    const sections = memberSections(
      views,
      dialect.grouping,
      localeTag,
      roles,
    );
    if (!collapsed) return memberListItems(sections);
    // The card lists who is here under its own title; a hoisted role's group keeps its heading.
    const here = sections.filter((section) => section.id === "online" || section.id === "role");
    return memberListItems(here, here.some((section) => section.id === "role"));
  }, [collapsed, dialect.grouping, localeTag, roles, views]);

  // The phone's list, built only on a phone (the desktop list above is the other one).
  const mobileItems = useMemo(() => mobile ? memberListItems(memberSections(views, "presence", localeTag, roles))
    .filter(item => item.kind !== "head" || item.section !== "all") : [], [mobile, views, localeTag, roles]);
  // The multi-select: the rows it can tick in the order the list shows them, and the ticks the
  // list still holds (a member who leaves meanwhile drops out of it).
  const selectableIds = useMemo(
    () => (mobile ? mobileItems : items).flatMap((item) => (item.kind === "row" && canSelectMember(item.view.member) ? [item.view.accountId] : [])),
    [items, mobile, mobileItems],
  );
  const onToggle = useCallback(
    (id: string, range: boolean) => setSelection((current) => toggleMemberSelection(current, selectableIds, id, range)),
    [selectableIds],
  );
  useEffect(() => {
    setSelection((current) => pruneMemberSelection(current, new Set(allViews.map((view) => view.accountId))));
  }, [allViews]);
  useEffect(() => {
    if (!selecting) setSelection(EMPTY_MEMBER_SELECTION);
  }, [selecting]);
  useEffect(() => {
    setSelectMode(false);
  }, [spaceId]);
  const rowSelection = useMemo(
    () => (selecting ? { selected: selection.selected, onToggle } : undefined),
    [onToggle, selecting, selection.selected],
  );
  const massAct = (action: "kick" | "ban") => {
    const accountIds = [...selection.selected];
    if (accountIds.length === 0) return;
    massDeny(
      { action, accountIds, title: action === "ban" ? text.massBanTitle(accountIds.length) : text.massRemoveTitle(accountIds.length) },
      () => setSelectMode(false),
    );
  };

  // Presence changes re-render with a fresh clock for "last seen".
  const nowMs = useMinuteNow();
  const standing = useMemo<ScopedLocalStanding>(
    () => ({ isOwner, isAdmin, permissions }),
    [isAdmin, isOwner, permissions],
  );
  // Every reader's person actions on a member follow the contact state.
  const relations = useMemo(() => new Map(contacts.map((contact) => [contact.accountId, contact.state])), [contacts]);
  const relationOf = useCallback((id: string): MemberRelation => relations.get(id) ?? null, [relations]);
  const relation = useMemberRelation(accountId, spaceId, localName, onSnapshot);
  const context = useMemo<Omit<MemberRowContext, "register">>(
    () => ({
      spaceId,
      readerAccountId: accountId,
      standing,
      moderation,
      rolesEntry,
      held: permissions,
      timeouts,
      selection: rowSelection,
      hidingSelf: presence !== null && !presence.sharing,
      onModerate: moderate,
      onTransfer: transfer.start,
      relationOf,
      onRelation: relation.onRelation,
      sendingFriendRequests: relation.sending,
    }),
    [
      accountId,
      moderate,
      moderation,
      permissions,
      presence?.sharing,
      relation.onRelation,
      relation.sending,
      relationOf,
      rolesEntry,
      rowSelection,
      spaceId,
      standing,
      timeouts,
      transfer.start,
    ],
  );

  const title =
    dialect.kind === "peers" ? admin.peersTitle : collapsed ? admin.hereNowTitle : admin.membersTitle;
  const action =
    dialect.action === "invite" && !scopedSpaceCapabilities({ isOwner, permissions }).invite
      ? "close"
      : dialect.action;

  if (mobile) return <>
    <MobileMembers items={mobileItems} phase={phase} error={phase === "error" ? text.errorMessage(entry?.errorCode ?? null) : null}
      searchComplete={!searching || search.complete}
      query={query} onQuery={setQuery} onRetry={() => void fetchScopedSpaceMembers(scopedSpaceQueryStore, spaceId)}
      onShown={onShown} onOpen={view => openPersonProfile(view.accountId, spaceId)}
      selection={{
        active: selecting, canStart: canSelect, selected: selection.selected,
        onStart: id => { setSelectMode(true); setSelection(toggleMemberSelection(EMPTY_MEMBER_SELECTION, selectableIds, id, false)); },
        onToggle: id => onToggle(id, false), onCancel: () => setSelectMode(false),
        ...(moderation?.canKick === true ? { onRemove: () => massAct("kick") } : {}),
        ...(moderation?.canBan === true ? { onBan: () => massAct("ban") } : {}),
      }}
      statusOf={view => memberStatus(view, context, personPresenceOf, localeTag, admin, nowMs).status}
      actionsOf={(view, viewRoles) => memberMenuItems(view, { ...context, register: () => undefined }, messages, viewRoles)}
      onInvite={scopedSpaceCapabilities({ isOwner, permissions }).invite ? () => setMobileInviteOpen(true) : undefined}
      notice={<><ScopedJoinRequestsNotice spaceId={spaceId} />{moderationData?.status === "error" && <HubCallout tone="danger" title={admin.moderationUnavailable}>{text.errorMessage(moderationData.errorCode)}</HubCallout>}
        {relation.failure && <HubCallout tone="danger" title={messages.shortCodes.memberRequestFailed(relation.failure.name)}
          actions={<HubButton variant="ghost" onClick={relation.dismissFailure}>{messages.shortCodes.dismiss}</HubButton>}>
          {messages.people.error(relation.failure.errorCode)}</HubCallout>}</>}
      after={<>{!query.trim() && members.length === 1 && <p className="mobile-members-alone">{admin.onlyYou}</p>}
        {searching && search.hasMore && <HubButton disabled={search.loading} onClick={search.more}>{text.searchShowMore}</HubButton>}</>} />
    <ScopedInviteDialog spaceId={spaceId} spaceName={spaceName} contacts={contacts} open={mobileInviteOpen} onClose={() => setMobileInviteOpen(false)} />
    {transfer.dialog}
  </>;

  // The header's one control (invite, find or close). In the overlay sheet, whose header row titles
  // the panel and closes it, invite and find move to that row's end and this header steps aside.
  const actionControl =
    action === "invite" ? (
      <InviteButton spaceId={spaceId} spaceName={spaceName} contacts={contacts} />
    ) : action === "find" ? (
      <HubIconButton
        label={finding ? admin.findClose : admin.findMember}
        size="sm"
        pressed={finding}
        data-member-part="find"
        icon={<Search aria-hidden="true" size={16} />}
        onClick={() => {
          setFinding((open) => !open);
          setQuery("");
        }}
      />
    ) : action === "close" ? (
      <HubIconButton
        label={text.closePanel}
        size="sm"
        data-member-part="close"
        icon={<CloseIcon aria-hidden="true" size={18} />}
        onClick={onClose}
      />
    ) : null;
  // The multi-select's toggle sits beside it, for a reader who may remove or ban.
  const selectControl = canSelect ? (
    <HubIconButton
      label={selecting ? text.selectMembersDone : text.selectMembers}
      size="sm"
      pressed={selecting}
      data-member-part="select"
      icon={<ListChecks aria-hidden="true" size={16} />}
      onClick={() => setSelectMode((on) => !on)}
    />
  ) : null;

  return (
    <section
      ref={panelRef}
      data-scope="space-members"
      data-part="root"
      data-kind={dialect.kind}
      data-collapsed={collapsed ? "" : undefined}
      aria-label={title} className="hub-empty-body hub-has-scope hub-scope-space-members hub-has-part hub-part-root"
    >
      <header data-scope="space-members" data-part="header" className="hub-has-scope hub-scope-space-members hub-has-part hub-part-header">
        <div data-scope="space-members" data-part="heading" className="hub-has-scope hub-scope-space-members hub-has-part hub-part-heading">
          {dialect.kicker === true && spaceName !== "" && <SpaceKicker name={spaceName} />}
          <h2 data-scope="space-members" data-part="title" className="hub-has-scope hub-scope-space-members hub-has-part hub-part-title">
            {title}
          </h2>
          {normalPhase === "ready" && <MembersCount panel={dialect} tally={tally} bots={paging?.bots ?? 0} />}
        </div>
        {trailing === null && <>{selectControl}{actionControl}</>}
      </header>
      {trailing !== null && (action !== "close" || selectControl !== null) && createPortal(<>{selectControl}{action !== "close" && actionControl}</>, trailing)}
      <ScopedJoinRequestsNotice spaceId={spaceId} />

      {selecting && (
        <div data-scope="space-members" data-part="select-bar"
          className="hub-has-scope hub-scope-space-members hub-has-part hub-part-select-bar"
        >
          <span data-scope="space-members" data-part="select-count" role="status"
            className="hub-has-scope hub-scope-space-members hub-has-part hub-part-select-count"
          >
            {text.selectionCount(selection.selected.size)}
          </span>
          {moderation?.canKick === true && (
            <HubButton type="button" size="sm" variant="secondary" disabled={selection.selected.size === 0}
              onClick={() => massAct("kick")}>
              {text.massRemove}
            </HubButton>
          )}
          {moderation?.canBan === true && (
            <HubButton type="button" size="sm" variant="danger" disabled={selection.selected.size === 0}
              onClick={() => massAct("ban")}>
              {text.banMember}
            </HubButton>
          )}
        </div>
      )}

      {finding && (
        <div data-scope="space-members" data-part="find" className="hub-has-scope hub-scope-space-members hub-has-part hub-part-find">
          <HubSearchField
            value={query}
            onValueChange={setQuery}
            clearLabel={admin.findClear}
            label={admin.findMember}
            placeholder={admin.findPlaceholder}
          />
        </div>
      )}

      {dialect.kind === "peers" && normalPhase === "ready" && tally.online !== null && (
        <PeersMap views={fullViews} tally={tally} />
      )}

      {dialect.waitingNote === true && phase === "ready" && showPeersNote && (
        <p data-scope="space-members" data-part="note" className="hub-has-scope hub-scope-space-members hub-has-part hub-part-note">
          <b>{admin.waitingForPeers}</b> {admin.waitingForPeersDetail(spaceName)}
        </p>
      )}

      {phase === "ready" && moderationData?.status === "error" && (
        <div data-scope="space-members" data-part="notice" className="hub-has-scope hub-scope-space-members hub-has-part hub-part-notice">
          <HubCallout tone="danger" icon={<TriangleAlert size={16} />} title={admin.moderationUnavailable}>
            {text.errorMessage(moderationData.errorCode)}
          </HubCallout>
        </div>
      )}

      {relation.failure !== null && (
        <div data-scope="space-members" data-part="notice" className="hub-has-scope hub-scope-space-members hub-has-part hub-part-notice">
          <HubCallout
            tone="danger"
            icon={<TriangleAlert size={16} />}
            title={messages.shortCodes.memberRequestFailed(relation.failure.name)}
            actions={
              <HubButton type="button" variant="ghost" size="sm" onClick={relation.dismissFailure}>
                {messages.shortCodes.dismiss}
              </HubButton>
            }
          >
            {messages.people.error(relation.failure.errorCode)}
          </HubCallout>
        </div>
      )}

      {phase === "loading" && (
        <div data-scope="space-members" data-part="skeleton" role="status" aria-label={text.memberPanelLoading} className="hub-has-scope hub-scope-space-members hub-has-part hub-part-skeleton">
          {Array.from({ length: SKELETON_ROWS }, (_unused, index) => (
            <div key={index} data-scope="space-members" data-part="skeleton-row" style={{ height: metrics.row }} className="hub-has-scope hub-scope-space-members hub-has-part hub-part-skeleton-row">
              <HubSkeleton shape="circle" />
              <HubSkeleton shape="line" width={index % 2 === 0 ? "medium" : "short"} />
            </div>
          ))}
        </div>
      )}

      {phase === "error" && (
        <HubEmptyState
          kind="error"
          title={text.memberPanelErrorTitle}
          description={text.errorMessage(entry?.errorCode ?? null)}
          actions={
            <HubButton
              type="button"
              variant="secondary"
              size="sm"
              onClick={() => void fetchScopedSpaceMembers(scopedSpaceQueryStore, spaceId)}
            >
              {text.retry}
            </HubButton>
          }
        />
      )}

      {phase === "empty" && <HubEmptyState description={text.memberPanelEmpty} />}

      {phase === "ready" && (
        <ScopedMemberSections
          items={items}
          metrics={metrics}
          experience={experience}
          reducedMotion={effective.motion === "reduced"}
          label={title}
          headLabel={(head) => <SectionHead panel={dialect} head={head} />}
          context={context}
          onShown={onShown}
          after={
            <>
              {searching && search.complete && items.length === 0 && (
                <p data-scope="space-members" data-part="alone" className="hub-has-scope hub-scope-space-members hub-has-part hub-part-alone">
                  {admin.findNone}
                </p>
              )}
              {searching && search.hasMore && <HubButton disabled={search.loading} onClick={search.more}>{text.searchShowMore}</HubButton>}
              {!finding && members.length === 1 && (
                <p data-scope="space-members" data-part="alone" className="hub-has-scope hub-scope-space-members hub-has-part hub-part-alone">
                  {admin.onlyYou}
                </p>
              )}
            </>
          }
        />
      )}

      {normalPhase === "ready" && (
        <MembersFoot
          dialect={dialect}
          spaceId={spaceId}
          views={fullViews}
          tally={tally}
          collapsed={collapsed}
          onToggle={dialect.collapsible && tally.online !== null ? () => setExpanded((open) => !open) : null}
          meshOpen={meshOpen}
          onMeshToggle={() => setMeshOpen((open) => !open)}
        />
      )}
      {transfer.dialog}
    </section>
  );
}

/** Relay's kicker above the title: "SPACE, a middle dot, <name>". */
function SpaceKicker({ name }: { name: string }) {
  const { messages } = useI18n();
  return (
    <p data-scope="space-members" data-part="kicker" aria-hidden="true" className="hub-has-scope hub-scope-space-members hub-has-part hub-part-kicker">
      <span>{messages.spaceAdmin.spaceKicker}</span>
      <span data-scope="space-members" data-part="kicker-sep" className="hub-has-scope hub-scope-space-members hub-has-part hub-part-kicker-sep">
        {"\u00b7"}
      </span>
      <span data-user-text="">{name}</span>
    </p>
  );
}

/** The count's hover breakdown, or null when the Space has no bots to name. */
export function memberCountBreakdown(total: number, bots: number, admin: MessageCatalog["spaceAdmin"]): string | null {
  if (bots <= 0) return null;
  return admin.membersBreakdown(total, Math.max(0, total - bots), bots);
}

/** The header's count as each concept prints it; online only once presence answered. */
function MembersCount({ panel, tally, bots }: { panel: MemberPanelTrait; tally: MemberTally; bots: number }) {
  const { messages } = useI18n();
  const admin = messages.spaceAdmin;
  const { online, total } = tally;
  let content: ReactNode;
  switch (panel.count) {
    case "online-of":
      content = online === null ? String(total) : admin.onlineOf(online, total);
      break;
    case "online-of-total":
      content = online === null ? admin.totalCount(total) : admin.onlineAndTotal(online, total);
      break;
    case "members":
      content =
        online === null ? (
          admin.membersCount(total)
        ) : (
          <>
            <b data-numeric="">{online}</b> {admin.ofTotalOnline(total)}
          </>
        );
      break;
    case "padded-caps":
      content =
        online === null ? (
          <>
            <b data-numeric="">{pad2(total)}</b>
            {admin.membersCaps}
          </>
        ) : (
          <>
            <b data-numeric="">
              {pad2(online)}
              <span>/{total}</span>
            </b>
            {admin.onlineCaps}
          </>
        );
      break;
    default:
      content = String(total);
  }
  const count = (
    <span
      data-scope="space-members"
      data-part="count"
      data-numeric=""
      aria-label={online === null ? admin.membersCount(total) : admin.onlineAndTotal(online, total)}
      tabIndex={bots > 0 ? 0 : undefined} className="hub-has-scope hub-scope-space-members hub-has-part hub-part-count"
    >
      {content}
    </span>
  );
  // Hovering or focusing the count breaks the Space down: how many people, and how many bots.
  const breakdown = memberCountBreakdown(total, bots, admin);
  if (breakdown === null) return count;
  return (
    <HubTooltip kind="description" content={breakdown}>
      {count}
    </HubTooltip>
  );
}

/**
 * A group's heading in each concept's words ("Here now", "Online", "Direct", "Online" in Relay's
 * numbered style); a hoisted role's group (test round 1, T10) is headed by the role's own name,
 * with its badge.
 */
export function SectionHead({ panel, head }: { panel: MemberPanelTrait; head: MemberHeadItem }) {
  const { messages } = useI18n();
  const words = messages.spaceAdmin.sections;
  const { section, role, count } = head;
  const roleColor = useRoleColor(role?.color ?? null);
  const hereNow = panel.onlineHead === "here-now";
  const word =
    role !== null
      ? role.name
      : section === "online" && hereNow
        ? words.hereNow
        : section === "offline" && panel.offlineHead === "away"
          ? words.away
          : words[section];
  return (
    <>
      <span
        data-scope="space-members"
        data-part="head-glyph"
        data-section={section}
        style={roleColor === undefined ? undefined : { background: roleColor }}
        aria-hidden="true" className="hub-has-scope hub-scope-space-members hub-has-part hub-part-head-glyph"
      />
      {role?.badge != null && (
        <span data-scope="space-members" data-part="head-badge" className="hub-has-scope hub-scope-space-members hub-has-part hub-part-head-badge">
          <ScopedRoleBadge badge={role.badge} roleName={role.name} color={roleColor} decorative />
        </span>
      )}
      <span
        data-scope="space-members"
        data-part="head-text"
        data-role={role === null ? undefined : ""}
        data-user-text={role === null ? undefined : ""} className="hub-has-scope hub-scope-space-members hub-has-part hub-part-head-text"
      >
        {word}
      </span>
      <span data-scope="space-members" data-part="head-rule" aria-hidden="true" className="hub-has-scope hub-scope-space-members hub-has-part hub-part-head-rule" />
      <span data-scope="space-members" data-part="head-count" data-numeric="" className="hub-has-scope hub-scope-space-members hub-has-part hub-part-head-count">
        {panel.paddedCounts === true ? pad2(count) : count}
      </span>
    </>
  );
}

/**
 * The pack's link map of the members the rows show online (`peerLinkMap`): you, and each
 * member online, by the path of the live session this device holds with it, else without a line.
 */
function PeersMap({ views, tally }: { views: readonly MemberView[]; tally: MemberTally }) {
  const { messages } = useI18n();
  const LinkMap = useDecor("LinkMap");
  const { you, rtt } = messages.spaceAdmin;
  const map = usePeerLinkMap(views, { you, rtt });
  return (
    <div
      data-scope="space-members"
      data-part="map"
      data-direct={tally.direct}
      data-relayed={tally.relayed} className="hub-has-scope hub-scope-space-members hub-has-part hub-part-map"
    >
      <LinkMap nodes={map.nodes} edges={map.edges} focusId={PEER_MAP_SELF_NODE} />
    </div>
  );
}

/** The foot each concept ends the panel with (`MemberPanelTrait.foot`). */
function MembersFoot({
  dialect,
  spaceId,
  views,
  tally,
  collapsed,
  onToggle,
  meshOpen,
  onMeshToggle,
}: {
  dialect: MemberPanelTrait;
  spaceId: string;
  views: readonly MemberView[];
  tally: MemberTally;
  collapsed: boolean;
  onToggle: (() => void) | null;
  /** Horizon's sync foot shows its full mesh card. */
  meshOpen: boolean;
  onMeshToggle(): void;
}) {
  const { messages } = useI18n();
  const admin = messages.spaceAdmin;
  const linked = tally.direct + tally.relayed;
  switch (dialect.foot) {
    case "offline": {
      const offline = views.filter((view) => view.presence === "offline");
      return (
        <footer data-scope="space-members" data-part="foot" data-foot="offline" className="hub-has-scope hub-scope-space-members hub-has-part hub-part-foot">
          {collapsed && offline.length > 0 && (
            <div data-scope="space-members" data-part="offline-card" className="hub-has-scope hub-scope-space-members hub-has-part hub-part-offline-card">
              <span data-scope="space-members" data-part="offline-faces" aria-hidden="true" className="hub-has-scope hub-scope-space-members hub-has-part hub-part-offline-faces">
                {offline.slice(0, OFFLINE_FACES).map((view) => (
                  <HubAvatar key={view.accountId} seed={view.accountId} name={view.name} size="md" standalone={false} />
                ))}
              </span>
              <span data-scope="space-members" data-part="offline-text" className="hub-has-scope hub-scope-space-members hub-has-part hub-part-offline-text">
                <b>{admin.offlineCount(offline.length)}</b>
                {admin.offlineReach}
              </span>
            </div>
          )}
          {onToggle !== null && (
            <HubButton type="button" variant="ghost" size="sm" data-member-part="show-all" onClick={onToggle}>
              {collapsed ? admin.showAll(tally.total) : admin.showHereNow}
            </HubButton>
          )}
        </footer>
      );
    }
    case "facts":
      return (
        <footer data-scope="space-members" data-part="foot" data-foot="facts" className="hub-has-scope hub-scope-space-members hub-has-part hub-part-foot">
          <p data-scope="space-members" data-part="foot-row" data-row="space-id" className="hub-has-scope hub-scope-space-members hub-has-part hub-part-foot-row">
            <span>{admin.spaceIdLabel}</span>
            <span data-scope="space-members" data-part="foot-mono" aria-label={spaceId} className="hub-has-scope hub-scope-space-members hub-has-part hub-part-foot-mono">
              {spaceIdGroups(spaceId)}
            </span>
          </p>
        </footer>
      );
    case "mesh":
      if (tally.online === null) return null;
      return (
        <MeshFoot direct={tally.direct} relayed={tally.relayed} open={meshOpen} onToggle={onMeshToggle} />
      );
    case "shelf":
      if (tally.online === null) return null;
      return (
        <footer data-scope="space-members" data-part="foot" data-foot="shelf" className="hub-has-scope hub-scope-space-members hub-has-part hub-part-foot">
          <section data-scope="space-members" data-part="sync-card" aria-label={admin.linkedPeers(linked)} className="hub-has-scope hub-scope-space-members hub-has-part hub-part-sync-card">
            <p data-scope="space-members" data-part="sync-title" className="hub-has-scope hub-scope-space-members hub-has-part hub-part-sync-title">
              <RefreshCw aria-hidden="true" size={14} />
              <span>{admin.linkedPeers(linked)}</span>
            </p>
            {linked > 0 && <p data-scope="space-members" data-part="sync-line" className="hub-has-scope hub-scope-space-members hub-has-part hub-part-sync-line">
              {admin.shelfNote(tally.direct, tally.relayed)}
            </p>}
          </section>
        </footer>
      );
    case "service":
      return <ServiceFoot />;
    case "none":
      return null;
  }
}

/** Night Transit's service card: the pack's `ContextCard` with the real network facts. */
function ServiceFoot() {
  const ContextCard = useDecor("ContextCard");
  const network = useCanonicalStore((state) =>
    state.loadState.kind === "ready" ? state.loadState.snapshot.backend.network.state : "starting",
  );
  const storageDegraded = useCanonicalStore((state) =>
    state.loadState.kind === "ready" ? state.loadState.snapshot.backend.contentStorageDegraded : false,
  );
  const deviceList = useCanonicalStore((state) =>
    state.loadState.kind === "ready" && state.loadState.snapshot.account.state === "ready"
      ? state.loadState.snapshot.account.devices.items
      : null,
  );
  const devices = useMemo(
    () =>
      (deviceList ?? []).map((device) => ({
        id: device.deviceId,
        label: voiceDeviceCode(device.deviceId),
        state: device.status,
        local: device.isLocal,
      })),
    [deviceList],
  );
  const summary = useMemo(() => ({ network, storageDegraded }), [network, storageDegraded]);
  return (
    <footer data-scope="space-members" data-part="foot" data-foot="service" className="hub-has-scope hub-scope-space-members hub-has-part hub-part-foot">
      <ContextCard network={summary} voiceLinks={null} devices={devices} />
    </footer>
  );
}

/**
 * Horizon's sync foot (test round 1, T66): one compact row -- a small mesh, "Linked with N peers"
 * over the direct count (while anything is linked) and the relayed count -- that opens the full
 * mesh card below it on a press (a disclosure button, so Enter and Space work too). Closed by
 * default, so the member list keeps the column's height and ends above the row.
 */
export function MeshFoot({
  direct,
  relayed,
  open,
  onToggle,
}: {
  direct: number;
  relayed: number;
  open: boolean;
  onToggle(): void;
}) {
  const { messages } = useI18n();
  const admin = messages.spaceAdmin;
  const cardId = useId();
  const linked = direct + relayed;
  return (
    <footer
      data-scope="space-members"
      data-part="foot"
      data-foot="mesh"
      data-open={open ? "" : undefined} className="hub-has-scope hub-scope-space-members hub-has-part hub-part-foot"
    >
      <button
        type="button"
        data-scope="space-members"
        data-part="mesh-summary"
        aria-expanded={open}
        aria-controls={open ? cardId : undefined}
        onClick={onToggle} className="hub-has-scope hub-scope-space-members hub-has-part hub-part-mesh-summary"
      >
        <MeshArt direct={direct} relayed={relayed} glyph />
        <span data-scope="space-members" data-part="mesh-text" className="hub-has-scope hub-scope-space-members hub-has-part hub-part-mesh-text">
          <span data-scope="space-members" data-part="mesh-title" className="hub-has-scope hub-scope-space-members hub-has-part hub-part-mesh-title">
            {admin.linkedPeers(linked)}
          </span>
          {linked > 0 && (
            <span data-scope="space-members" data-part="mesh-fact" className="hub-has-scope hub-scope-space-members hub-has-part hub-part-mesh-fact">
              {admin.directCount(direct)}
            </span>
          )}
          {relayed > 0 && (
            <span data-scope="space-members" data-part="mesh-fact" className="hub-has-scope hub-scope-space-members hub-has-part hub-part-mesh-fact">
              {admin.relayedCount(relayed)}
            </span>
          )}
        </span>
        <ChevronDown
          aria-hidden="true"
          size={14}
          data-scope="space-members"
          data-part="mesh-chevron" className="hub-has-scope hub-scope-space-members hub-has-part hub-part-mesh-chevron"
        />
      </button>
      {open && (
        <section
          id={cardId}
          data-scope="space-members"
          data-part="sync-card"
          aria-label={admin.linkedPeers(linked)} className="hub-has-scope hub-scope-space-members hub-has-part hub-part-sync-card"
        >
          <MeshArt direct={direct} relayed={relayed} />
          <div data-scope="space-members" data-part="sync-body" className="hub-has-scope hub-scope-space-members hub-has-part hub-part-sync-body">
            <p data-scope="space-members" data-part="sync-line" className="hub-has-scope hub-scope-space-members hub-has-part hub-part-sync-line">
              <Zap aria-hidden="true" size={12} />
              {admin.directCount(direct)}
            </p>
            {relayed > 0 && (
              <p data-scope="space-members" data-part="sync-line" className="hub-has-scope hub-scope-space-members hub-has-part hub-part-sync-line">
                <Waypoints aria-hidden="true" size={12} />
                {admin.relayedCount(relayed)}
              </p>
            )}
          </div>
        </section>
      )}
    </footer>
  );
}

/** The most sessions Horizon's mesh draws; a "+N" says how many more the card counts. */
const MESH_MAX_NODES = 12;

/**
 * Horizon's sync mesh (the mockup's `meshSVG`, still): you at the centre and
 * one node per live session around you (at most `MESH_MAX_NODES`, the relayed
 * ones in their share, a relayed one dashed). Decorative;
 * the card's text says the same, with every session counted. As the foot row's
 * `glyph` it draws small and leaves the "+N" to the open card.
 */
function MeshArt({
  direct,
  relayed,
  glyph = false,
}: {
  direct: number;
  relayed: number;
  glyph?: boolean;
}) {
  const linked = direct + relayed;
  const count = Math.min(linked, MESH_MAX_NODES);
  const relayCount = relayed === 0 ? 0 : Math.max(1, Math.round((count * relayed) / linked));
  const nodes = Array.from({ length: count }, (_unused, index) => {
    const angle = -Math.PI / 2 + (index / count) * Math.PI * 2 + 0.35;
    return {
      x: Math.round((50 + 38 * Math.cos(angle)) * 10) / 10,
      y: Math.round((52 + 38 * Math.sin(angle) * 0.86) * 10) / 10,
      relay: index >= count - relayCount,
    };
  });
  return (
    <svg
      data-scope="space-members"
      data-part="mesh"
      data-size={glyph ? "glyph" : undefined}
      viewBox="0 0 100 104"
      aria-hidden="true"
      focusable="false" className="hub-has-scope hub-scope-space-members hub-has-part hub-part-mesh"
    >
      {nodes.map((node, index) => (
        <path
          key={`edge-${index}`}
          d={`M50 52 L${node.x} ${node.y}`}
          data-part="mesh-edge"
          data-relay={node.relay ? "" : undefined} className="hub-has-part hub-part-mesh-edge"
        />
      ))}
      {nodes.map((node, index) => (
        <circle
          key={`node-${index}`}
          cx={node.x}
          cy={node.y}
          r={node.relay ? 4 : 4.5}
          data-part="mesh-node"
          data-relay={node.relay ? "" : undefined} className="hub-has-part hub-part-mesh-node"
        />
      ))}
      <circle cx={50} cy={52} r={11} data-part="mesh-halo" className="hub-has-part hub-part-mesh-halo" />
      <circle cx={50} cy={52} r={6.5} data-part="mesh-you" className="hub-has-part hub-part-mesh-you" />
      <circle cx={50} cy={52} r={2.6} data-part="mesh-core" className="hub-has-part hub-part-mesh-core" />
      {!glyph && linked > count && (
        <text x={98} y={102} textAnchor="end" data-part="mesh-more" className="hub-has-part hub-part-mesh-more">
          {`+${linked - count}`}
        </text>
      )}
    </svg>
  );
}

/** The invite button in the header: it opens the invite dialog, the one the Space menu opens too. */
function InviteButton({
  spaceId,
  spaceName,
  contacts,
}: {
  spaceId: string;
  spaceName: string;
  contacts: readonly ContactSnapshot[];
}) {
  const { messages } = useI18n();
  const [open, setOpen] = useState(false);
  return (
    <>
      <button
        type="button"
        className="hub-icon-button hub-has-scope hub-scope-icon-button hub-has-part hub-part-root"
        data-scope="icon-button"
        data-part="root"
        data-size="sm"
        data-tone="neutral"
        data-member-part="invite"
        aria-label={messages.scopedSpaces.invitePeople}
        aria-haspopup="dialog"
        onClick={() => setOpen(true)}
      >
        <span data-scope="icon-button" data-part="icon" aria-hidden="true" className="hub-has-scope hub-scope-icon-button hub-has-part hub-part-icon">
          <UserPlus size={18} />
        </span>
      </button>
      <ScopedInviteDialog
        spaceId={spaceId}
        spaceName={spaceName}
        open={open}
        onClose={() => setOpen(false)}
        contacts={contacts}
      />
    </>
  );
}
