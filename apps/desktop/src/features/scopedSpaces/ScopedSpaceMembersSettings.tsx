// Space settings > Members (0.0.1 test #209): the same member rows, roles and presence the
// right-side members panel draws, with a search field and the panel's virtualized list. The
// list was missing by design: the section only held the owner line and a bare transfer picker.
// Every row action reuses the members panel's existing commands: roles (behind `useConfirm`),
// kick and ban (`useScopedModeration`), and the owner's typed-name ownership offer. The old bare
// transfer input is gone; offering is an owner-only row action, and the open offer waits here
// with its Withdraw action.

import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { Bot } from "lucide-react";
import { useStore } from "zustand";

import { useSpacePresence } from "../../app/shell/spacePresence";
import type { ScopedPermission } from "../../bridge/scopedRolesBridge";
import type { ScopedRoleSummary } from "../../bridge/scopedRolesBridge";
import {
  SCOPED_MEMBER_CARDS_PER_REQUEST,
  scopedRequestMemberCards,
  type ScopedSpaceMember,
} from "../../bridge/scopedSpacesBridge";
import { useI18n } from "../../i18n/I18nProvider";
import { MobileMembers } from "../../mobile/MobileMembers";
import { isMobileRuntime } from "../../shared/platform/mobileRuntime";
import { appliedAppearanceStore } from "../../shared/theme/applyAppearance";
import { getThemePack } from "../../shared/theme/packRegistry";
import { toast } from "../../shared/ui/overlay/toast";
import { useConfirm } from "../../shared/ui/overlay/useConfirm";
import { HubAvatar } from "../../shared/ui/primitive/HubAvatar";
import { HubButton } from "../../shared/ui/primitive/HubButton";
import { HubCallout } from "../../shared/ui/primitive/HubCallout";
import { HubEmptyState } from "../../shared/ui/primitive/HubEmptyState";
import { HubSearchField } from "../../shared/ui/primitive/HubSearchField";
import { HubSkeleton } from "../../shared/ui/primitive/HubSkeleton";
import { usePersonPresenceLookup } from "../../shared/presence/contactPresenceStore";
import { BotAddDialog } from "../bots/BotAddDialog";
import { useCanonicalStore } from "../../state/canonical/canonicalStore";
import { useRootPassword } from "../lock/useRootPassword";
import { openPersonProfile } from "../profile/PersonProfileModal";

import { memberMenuItems } from "./memberRowActions";
import {
  createMemberViewCache,
  memberListItems,
  memberSections,
  mergeMemberSearch,
  type MemberView,
} from "./memberSections";
import { memberStatus, useMinuteNow, type MemberRowContext } from "./ScopedMemberRow";
import { ScopedMemberSections } from "./ScopedMemberSections";
import { SectionHead } from "./ScopedMemberPanel";
import { useScopedModeration } from "./ScopedModerationDialog";
import { useScopedOwnershipOffer } from "./ScopedOwnershipOffer";
import { withdrawScopedOwnershipOfferAction } from "./scopedRoleActions";
import type { ScopedActionResult } from "./scopedSpaceActions";
import { useScopedNaming } from "./useScopedNaming";
import { useMemberSearch } from "./useMemberSearch";
import { rememberScopedMemberOnScreen, useScopedMemberPaging } from "./scopedMemberPaging";
import {
  fetchScopedSpaceMembers,
  fetchScopedSpaceModeration,
  loadMoreScopedSpaceMembers,
} from "./scopedSpaceQueries";
import {
  scopedMembersKey,
  scopedModerationKey,
} from "./scopedSpaceQueryRuntime";
import {
  scopedSpaceQueryStore,
  useScopedSpaceQuery,
  type ScopedQueryEntry,
} from "./scopedSpaceQueryStore";
import { scopedListPhase } from "./scopedSpaceViewModel";
import { scopedAuthor } from "./scopedTimelineAdapter";

const NO_MEMBERS: readonly ScopedSpaceMember[] = [];
const NO_ROLES: readonly ScopedRoleSummary[] = [];
const NO_ACCOUNTS: ReadonlySet<string> = new Set();
const SKELETON_ROWS = 6;

export function ScopedSpaceMembersSection({
  spaceId,
  spaceName,
  ownerAccountId,
  isOwner,
  isAdmin = false,
  permissions,
  membersEntry,
  rolesEntry,
}: {
  spaceId: string;
  spaceName: string;
  ownerAccountId: string | null;
  isOwner: boolean;
  isAdmin?: boolean;
  permissions: readonly ScopedPermission[];
  membersEntry: ScopedQueryEntry | null;
  rolesEntry: ScopedQueryEntry | null;
}) {
  const { messages, localeTag } = useI18n();
  const text = messages.scopedSpaces;
  const admin = messages.spaceAdmin;
  const effective = useStore(appliedAppearanceStore, (state) => state.effective);
  const experience = effective.experience;
  const dialect = getThemePack(experience).memberPanel;
  const metrics = dialect.metrics;
  const mobile = isMobileRuntime();
  const accountId = useCanonicalStore((state) =>
    state.loadState.kind === "ready" && state.loadState.snapshot.account.state === "ready"
      ? state.loadState.snapshot.account.accountId
      : "",
  );
  const [query, setQuery] = useState("");
  const [addingBot, setAddingBot] = useState(false);
  const canAddBot = isOwner || isAdmin;
  const searching = query.trim() !== "";
  const search = useMemberSearch(accountId, spaceId, searching ? query : "", text.searchMembersFailed);
  const moderationEntry = useScopedSpaceQuery(accountId, scopedModerationKey(spaceId));
  const presence = useSpacePresence(accountId, spaceId);
  const paging = useScopedMemberPaging(spaceId);
  const loadedMembers = membersEntry?.kind === "members" ? membersEntry.members : NO_MEMBERS;
  const roles = rolesEntry?.kind === "roles" ? rolesEntry.roles : NO_ROLES;
  const openOffer = rolesEntry?.kind === "roles"
    ? (rolesEntry.offers.find((offer) => offer.byMe) ?? null)
    : null;

  useEffect(() => {
    void fetchScopedSpaceMembers(scopedSpaceQueryStore, spaceId);
    void fetchScopedSpaceModeration(scopedSpaceQueryStore, spaceId);
  }, [spaceId]);

  const members = useMemo(
    () => searching
      ? [...new Map([...loadedMembers, ...search.members].map((member) => [member.accountId, member])).values()]
      : loadedMembers,
    [loadedMembers, search.members, searching],
  );
  const naming = useScopedNaming(spaceId, members);
  const viewsOf = useMemo(() => createMemberViewCache(), []);
  // F5: a presence answer that changes nothing visible keeps the views.
  const presenceKey = useMemo(
    () => presence === null ? "" : `${presence.sharing}:` + presence.members
      .map((member) => `${member.accountId}:${member.online ? 1 : 0}:${member.lastSeenMs ?? ""}:${member.mirror ? 1 : 0}`)
      .sort().join("|"),
    [presence],
  );
  const presenceRef = useRef(presence);
  presenceRef.current = presence;
  const allViews = useMemo(
    () => viewsOf(members, presenceRef.current, naming, roles),
    [members, naming, presenceKey, roles, viewsOf],
  );
  const loadedIds = useMemo(() => new Set(loadedMembers.map((member) => member.accountId)), [loadedMembers]);
  const indexedIds = useMemo(() => new Set(search.members.map((member) => member.accountId)), [search.members]);
  const fullViews = useMemo(
    () => allViews.filter((view) => loadedIds.has(view.accountId)),
    [allViews, loadedIds],
  );
  const views = useMemo(
    () => searching
      ? mergeMemberSearch(fullViews, allViews.filter((view) => indexedIds.has(view.accountId)), query)
      : fullViews,
    [allViews, fullViews, indexedIds, query, searching],
  );
  const normalPhase = scopedListPhase(membersEntry, loadedMembers.length);
  const phase = searching ? (search.loading && views.length === 0 ? "loading" : "ready") : normalPhase;
  const items = useMemo(
    () => memberListItems(memberSections(views, dialect.grouping, localeTag, roles)),
    [dialect.grouping, localeTag, roles, views],
  );
  const mobileItems = useMemo(
    () => mobile ? memberListItems(memberSections(views, "presence", localeTag, roles)) : [],
    [localeTag, mobile, roles, views],
  );

  const moderationData = moderationEntry?.kind === "moderation" ? moderationEntry : null;
  const reported = moderationData?.moderation ?? null;
  const moderation = useMemo(
    () => reported === null ? null : {
      ...reported,
      canKick: reported.canKick && permissions.includes("kick"),
      canBan: reported.canBan && permissions.includes("ban"),
      canUnban: reported.canUnban && permissions.includes("unban"),
      canPurge: reported.canPurge && permissions.includes("delete_others_messages"),
    },
    [permissions, reported],
  );
  const moderate = useScopedModeration(spaceId);
  const transfer = useScopedOwnershipOffer(spaceId, spaceName);
  const password = useRootPassword(accountId);
  const [withdrawing, setWithdrawing] = useState(false);
  const personPresenceOf = usePersonPresenceLookup(accountId);
  const nowMs = useMinuteNow();
  const standing = useMemo(
    () => ({ isOwner, isAdmin, permissions }),
    [isAdmin, isOwner, permissions],
  );
  const confirm = useConfirm();
  const confirmRoleToggle = useCallback((
    member: Pick<MemberView, "accountId" | "name">,
    role: ScopedRoleSummary,
    assign: boolean,
    run: () => Promise<ScopedActionResult>,
  ) => {
    const memberStillListed = () => {
      const entry = scopedSpaceQueryStore.getState().entries[scopedMembersKey(spaceId)];
      if (entry?.kind !== "members" || entry.status !== "ready") return true;
      return entry.members.some((candidate) => candidate.accountId === member.accountId);
    };
    void confirm({
      title: assign
        ? text.roleAssignTitle(member.name, role.name)
        : text.roleRemoveTitle(member.name, role.name),
      description: assign ? text.roleAssignDetail(role.name) : text.roleRemoveDetail(role.name),
      confirmLabel: assign ? text.roleAssignConfirm : text.roleRemoveConfirm,
      tone: assign ? "neutral" : "danger",
      target: {
        key: `member-role:${spaceId}:${member.accountId}:${role.roleId}`,
        isCurrent: memberStillListed,
        invalidatedMessage: text.memberGone(member.name),
      },
      action: async () => {
        const result = await run();
        return result.ok ? { ok: true } : { ok: false, message: text.errorMessage(result.errorCode) };
      },
    });
  }, [confirm, spaceId, text]);
  const context = useMemo<Omit<MemberRowContext, "register">>(
    () => ({
      spaceId,
      readerAccountId: accountId,
      standing,
      moderation,
      rolesEntry,
      held: permissions,
      hidingSelf: presence !== null && !presence.sharing,
      onModerate: moderate,
      onTransfer: transfer.start,
      // Settings members act through the Space's management actions, not the person menu.
      personActions: false,
      relationOf: () => null,
      onRelation: () => undefined,
      sendingFriendRequests: NO_ACCOUNTS,
      // Settings keeps role changes in the row's menu, where every change asks first.
      roleControl: false,
      confirmRoleToggle,
    }),
    [
      accountId,
      confirmRoleToggle,
      moderation,
      moderate,
      permissions,
      presence?.sharing,
      rolesEntry,
      spaceId,
      standing,
      transfer.start,
    ],
  );

  const askedCards = useRef(new Set<string>());
  useEffect(() => {
    askedCards.current = new Set();
  }, [spaceId]);
  const onShown = useCallback((accountIds: string[], nearEnd: boolean) => {
    rememberScopedMemberOnScreen(spaceId, accountIds[0] ?? null);
    const wanted = accountIds.filter((id) => id !== accountId && !askedCards.current.has(id));
    for (let at = 0; at < wanted.length; at += SCOPED_MEMBER_CARDS_PER_REQUEST) {
      const chunk = wanted.slice(at, at + SCOPED_MEMBER_CARDS_PER_REQUEST);
      for (const id of chunk) askedCards.current.add(id);
      void scopedRequestMemberCards(spaceId, chunk).catch(() => {
        for (const id of chunk) askedCards.current.delete(id);
      });
    }
    if (!nearEnd) return;
    if (searching) search.more();
    else void loadMoreScopedSpaceMembers(scopedSpaceQueryStore, spaceId);
  }, [accountId, searching, search.more, spaceId]);

  const ownerMember = loadedMembers.find((member) => member.isOwner);
  const owner = ownerMember?.accountId ?? ownerAccountId;
  const ownerIsReader = ownerMember?.isLocal ?? isOwner;
  const ownerAuthor = owner === null ? null : scopedAuthor(owner, naming);
  const alone = !searching && loadedMembers.length <= 1;

  const statusOf = (view: MemberView) =>
    memberStatus(view, context, personPresenceOf, localeTag, admin, nowMs).status;
  const offerName = openOffer === null ? "" : scopedAuthor(openOffer.heirAccountId, naming).name;

  async function withdrawOffer() {
    if (openOffer === null || withdrawing) return;
    const secret = await password.request();
    if (secret === null) return;
    setWithdrawing(true);
    const result = await withdrawScopedOwnershipOfferAction(
      scopedSpaceQueryStore,
      spaceId,
      openOffer.offerId,
      secret,
    );
    setWithdrawing(false);
    toast.show(result.ok
      ? { tone: "positive", title: text.offerWithdrawn }
      : { tone: "danger", title: text.errorMessage(result.errorCode) });
  }

  return (
    <div data-scope="space-settings" data-part="section-body"
      className="hub-has-scope hub-scope-space-settings hub-has-part hub-part-section-body"
    >
      <div data-scope="space-settings" data-part="setting"
        className="hub-has-scope hub-scope-space-settings hub-has-part hub-part-setting"
      >
        <span data-scope="space-settings" data-part="setting-text"
          className="hub-has-scope hub-scope-space-settings hub-has-part hub-part-setting-text"
        >
          <b>{admin.ownerLabel}</b>
          {owner === null || ownerAuthor === null ? (
            <span>{admin.membersLoading}</span>
          ) : (
            <span tabIndex={-1} data-scope="space-ownership" data-part="owner"
              className="hub-has-scope hub-scope-space-ownership hub-has-part hub-part-owner"
            >
              <HubAvatar seed={owner} name={ownerAuthor.name} size="sm" standalone={false} />
              <span data-scope="space-ownership" data-part="owner-name" data-truncate="" data-user-text=""
                className="hub-has-scope hub-scope-space-ownership hub-has-part hub-part-owner-name"
              >
                {ownerAuthor.name}
              </span>
              {ownerIsReader && ownerAuthor.name !== text.authorYou && (
                <span data-scope="space-ownership" data-part="you"
                  className="hub-has-scope hub-scope-space-ownership hub-has-part hub-part-you"
                >
                  {admin.youSuffix}
                </span>
              )}
            </span>
          )}
        </span>
      </div>
      {openOffer !== null && (
        <div data-scope="space-ownership" data-part="offer"
          className="hub-has-scope hub-scope-space-ownership hub-has-part hub-part-offer"
        >
          <span data-scope="space-ownership" data-part="offer-text"
            className="hub-has-scope hub-scope-space-ownership hub-has-part hub-part-offer-text"
          >
            {text.offeredToWaiting(offerName)}
          </span>
          <HubButton
            type="button"
            variant="secondary"
            size="sm"
            state={Boolean(withdrawing) ? "busy" : "idle"}
            disabled={withdrawing}
            onClick={() => void withdrawOffer()}
          >
            {text.offerWithdraw}
          </HubButton>
        </div>
      )}
      {isOwner && alone && (
        <p data-scope="space-ownership" data-part="hint"
          className="hub-has-scope hub-scope-space-ownership hub-has-part hub-part-hint"
        >
          {admin.offerNobody}
        </p>
      )}

      {canAddBot && (
        <div data-scope="space-settings-members" data-part="add-bot"
          className="hub-has-scope hub-scope-space-settings-members hub-has-part hub-part-add-bot"
        >
          <HubButton
            type="button"
            variant="secondary"
            size="sm"
            icon={<Bot size={16} aria-hidden="true" />}
            onClick={() => setAddingBot(true)}
          >
            {messages.bots.add.title}
          </HubButton>
        </div>
      )}

      {mobile ? (
        <MobileMembers
          items={mobileItems}
          phase={phase}
          error={phase === "error" ? text.errorMessage(membersEntry?.errorCode ?? null) : null}
          searchComplete={!searching || search.complete}
          query={query}
          onQuery={setQuery}
          onRetry={() => void fetchScopedSpaceMembers(scopedSpaceQueryStore, spaceId)}
          onShown={onShown}
          onOpen={(view) => openPersonProfile(view.accountId, spaceId)}
          statusOf={statusOf}
          actionsOf={(view, viewRoles) =>
            memberMenuItems(view, { ...context, register: () => undefined }, messages, viewRoles)}
          notice={moderationData?.status === "error" && (
            <HubCallout tone="danger" title={admin.moderationUnavailable}>
              {text.errorMessage(moderationData.errorCode)}
            </HubCallout>
          )}
          after={searching && search.hasMore && (
            <HubButton disabled={search.loading} onClick={search.more}>{text.searchShowMore}</HubButton>
          )}
        />
      ) : (
        <div data-scope="space-settings-members" data-part="root"
          className="hub-has-scope hub-scope-space-settings-members hub-has-part hub-part-root"
        >
          <div data-scope="space-settings-members" data-part="find"
            className="hub-has-scope hub-scope-space-settings-members hub-has-part hub-part-find"
          >
            <HubSearchField
              value={query}
              onValueChange={setQuery}
              clearLabel={admin.findClear}
              label={admin.findMember}
              placeholder={admin.findPlaceholder}
            />
          </div>
          {phase === "loading" && (
            <div data-scope="space-settings-members" data-part="skeleton" role="status"
              aria-label={text.memberPanelLoading}
              className="hub-has-scope hub-scope-space-settings-members hub-has-part hub-part-skeleton"
            >
              {Array.from({ length: SKELETON_ROWS }, (_, index) => (
                <div key={index} data-scope="space-settings-members" data-part="skeleton-row"
                  style={{ height: metrics.row }}
                  className="hub-has-scope hub-scope-space-settings-members hub-has-part hub-part-skeleton-row"
                >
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
              description={text.errorMessage(membersEntry?.errorCode ?? null)}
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
              label={admin.membersTitle}
              headLabel={(head) => <SectionHead panel={dialect} head={head} />}
              context={context}
              onShown={onShown}
              after={
                <>
                  {searching && search.complete && items.length === 0 && (
                    <p data-scope="space-settings-members" data-part="none"
                      className="hub-has-scope hub-scope-space-settings-members hub-has-part hub-part-none"
                    >
                      {admin.findNone}
                    </p>
                  )}
                  {searching && search.hasMore && (
                    <HubButton disabled={search.loading} onClick={search.more}>{text.searchShowMore}</HubButton>
                  )}
                </>
              }
            />
          )}
        </div>
      )}
      {transfer.dialog}
      {password.prompt}
      {addingBot && (
        <BotAddDialog
          spaceId={spaceId}
          spaceName={spaceName}
          onClose={() => setAddingBot(false)}
          onAdded={() => void fetchScopedSpaceMembers(scopedSpaceQueryStore, spaceId)}
        />
      )}
    </div>
  );
}
