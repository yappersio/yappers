import {
  memo, useCallback, useLayoutEffect, useMemo, useRef, useState, type CSSProperties, type ReactNode,
} from "react";
import { useStore } from "zustand";
import { createStore, type StoreApi } from "zustand/vanilla";

import type { ContactSnapshot } from "../../bridge/backend";
import type { ScopedMessage } from "../../bridge/scopedMessageDto";
import type { ScopedRoleSummary } from "../../bridge/scopedRolesBridge";
import type { ScopedChannelSummary, ScopedSpaceMember } from "../../bridge/scopedSpacesBridge";
import { useI18n } from "../../i18n/I18nProvider";
import { packPalette } from "../../shared/theme/packRegistry";
import { useAppearance } from "../../shared/theme/useAppearance";
import { fnv1a32 } from "../../shared/ui/art/seed";
import { HubMessageGroup } from "../../shared/ui/composite/HubMessageGroup";
import { NotFriendMark, SameNameMemberMark } from "../../shared/ui/identity/AccountIdentity";
import { HubTimeline, type OlderStatus, type TimelineGroupInfo } from "../../shared/ui/composite/HubTimeline";
import type { NewestAction } from "../../shared/ui/composite/timeline/TimelinePosition";
import { localDayKey } from "../../shared/ui/composite/messageGrouping";
import { shareStructure } from "../../state/structuralShare";
import { MentionEnvironmentProvider, ChannelMentionProvider } from "../messageBody/mentionEnvironment";
import { impersonatedFriendInLists, memberNameIndex, sameNameElsewhere } from "../people/nameMatch";

import { ScopedBlockedRun, createRevealedStore } from "./ScopedBlockedNotice";
import { BotBadge } from "../people/BotBadge";
import { publishAuthorFacts, releaseAuthorFacts, useAuthorFacts, type AuthorFacts } from "./scopedAuthorFacts";
import { ScopedMessageRow, type ScopedMessageRowProps } from "./ScopedMessageRow";
import { ScopedRoleBadge } from "./ScopedRoleName";
import { useRoleSurfaces } from "./useRoleColor";
import { memberLookIndex, nameLookFor } from "./roleLookModel";
import {
  groupScopedMessages,
  reuseScopedGroups,
  scopedAuthor,
  scopedBlockedAuthors,
  scopedDayDetail,
  scopedDayDetailFormat,
  scopedDayFormat,
  scopedDayLabel,
  isScopedThreadStartLine,
  scopedGroupKeyOf,
  scopedMemberIndex,
  scopedMemberNames,
  scopedRoleLabel,
  scopedTimeFormat,
  type ScopedMessageGroup,
  type ScopedTimelineGroup,
} from "./scopedTimelineAdapter";
import { openPersonProfile } from "../profile/PersonProfileModal";
import { usePersonProfileHost } from "../profile/PersonProfileHost";
import { ScopedMemberContextMenu, type MemberMenuTarget } from "./ScopedMemberContextMenu";
import { ScopedThreadStartedLine } from "./threads/ScopedThreadSummaryBox";
import { useThreadActions } from "./threads/ThreadActionsContext";

export interface ScopedChannelTimelineProps {
  spaceId: string;
  channelId: string;
  channelName: string;
  /** The Space's channels the reader can see: a "#name" in the text opens one (#220). */
  channels?: readonly ScopedChannelSummary[];
  onOpenChannel?(channelId: string): void;
  localAccountId: string;
  /** The reader's own profile name, when set. */
  localName: string | null;
  contacts: readonly ContactSnapshot[];
  /** The Space's owner (the Owner label). */
  ownerAccountId: string | null;
  /** The Space's members and roles when both are loaded (role labels), else null. */
  members: readonly ScopedSpaceMember[] | null;
  roles: readonly ScopedRoleSummary[] | null;
  canDeleteOthers: boolean;
  /** The reader holds `pin_messages` in this channel. */
  canPin: boolean;
  /** The reader holds `add_reactions`. */
  canReact: boolean;
  /** The store's page list, newest first. */
  messages: readonly ScopedMessage[];
  /** The reader's sends the backend has not confirmed yet, oldest first (`pendingScopedMessage`). */
  pending: readonly ScopedMessage[];
  /** Confirmed message ids to the local ids their pending rows had: the rows keep their keys. */
  rowKeys: ReadonlyMap<string, string>;
  hasOlder: boolean;
  olderStatus: OlderStatus;
  onLoadOlder(): void | Promise<boolean>;
  /** The page list stops short of the newest message (audit FE-04): newer pages load below. */
  hasNewer?: boolean;
  newerStatus?: OlderStatus;
  onLoadNewer?(): void | Promise<boolean>;
  /** The jump pill while `hasNewer`: show the newest messages again. */
  onJumpToNewest?(): Promise<boolean>;
  /** The reader's top row, or null while the timeline follows the newest message. */
  onReaderRow?(messageId: string | null): void;
  /** Each change scrolls to the newest message (a send while older messages were shown). */
  followRequest?: NewestAction;
  subscribeToSendConfirmation?(listener: () => void): () => void;
  onReachNewest(): void;
  /** The beginning of the channel (`ChannelStart` and its sentence), shown once the oldest page is loaded. */
  head: ReactNode;
  /** The oldest message the reader had not seen when the channel opened ("New messages" divider). */
  newDividerId: string | null;
  /** The divider fades (keeping its space) once the channel is marked read. */
  dividerRead: boolean;
  editingId: string | null;
  onEdit(message: ScopedMessage): void;
  /** A message to jump to and highlight for 2 s (search results). */
  highlightId: string | null;
  onHighlightEnd(messageId: string): void;
  threadAnchor?: string;
  placement?: "stage" | "panel";
}

/**
 * The channel's messages over P1E's `HubTimeline` (design-system 6.46,
 * 10.2): the timeline owns scrolling, older pages, anchoring, dividers, the
 * jump pill, windowing and arrivals; this adapter hands it groups in
 * reading order (`scopedTimelineAdapter.ts`) and renders each group with
 * its author's name (a friend's name, the reader's own, else the id
 * prefix), its label (Owner, Admin, else the first role) and its rows.
 * Messages from blocked authors collapse into one row per run
 * (`ScopedBlockedBar`) that shows them in place and hides them again; a jump
 * to one of them shows its run. Memoised with stable callbacks, so nothing
 * outside the channel's own data re-renders its groups.
 */
export const ScopedChannelTimeline = memo(function ScopedChannelTimeline({
  spaceId,
  channelId,
  channelName,
  channels = [],
  onOpenChannel,
  localAccountId,
  localName,
  contacts,
  ownerAccountId,
  members,
  roles,
  canDeleteOthers,
  canPin,
  canReact,
  messages: pages,
  pending,
  rowKeys,
  hasOlder,
  olderStatus,
  onLoadOlder,
  hasNewer = false,
  newerStatus = "idle",
  onLoadNewer,
  onJumpToNewest,
  onReaderRow,
  followRequest,
  subscribeToSendConfirmation,
  onReachNewest,
  head,
  newDividerId,
  dividerRead,
  editingId,
  onEdit,
  highlightId,
  onHighlightEnd,
  threadAnchor,
  placement = "stage",
}: ScopedChannelTimelineProps) {
  const inThread = threadAnchor !== undefined;
  const scope = `space:${localAccountId}:${spaceId}:${channelId}:${threadAnchor ?? placement}`;
  const { localeTag, messages } = useI18n();
  const personProfile = usePersonProfileHost();
  const openAuthor = useCallback(
    (peerAccountId: string, anchor?: HTMLElement | null) => {
      if (personProfile !== null) personProfile(peerAccountId, anchor, spaceId);
      else openPersonProfile(peerAccountId, spaceId);
    },
    [personProfile, spaceId],
  );
  // The member menu of an author's name or avatar (0.0.1 test #98), the members panel's own.
  const [authorMenu, setAuthorMenu] = useState<MemberMenuTarget | null>(null);
  const text = messages.scopedSpaces;
  // Who is blocked comes from the contacts, current after a Block or an Unblock (cached pages
  // keep the flag they were read with).
  const blockedAuthors = useMemo(() => scopedBlockedAuthors(contacts), [contacts]);
  // The pending rows at the newest end; a confirmed send keeps its pending row's key.
  const newestFirst = useMemo(
    () => (pending.length === 0 ? pages : [...[...pending].reverse(), ...pages]),
    [pages, pending],
  );
  // Groups whose messages did not change keep their objects, so only the touched ones re-render.
  const previousGroups = useRef<ScopedTimelineGroup[]>([]);
  // Where threads are offered, a standalone thread's first message is a system line of its own
  // in the channel; inside the thread (its panel) it is an ordinary message.
  const threadActions = useThreadActions();
  const threadLines = !inThread && threadActions !== null;
  const groups = useMemo(() => {
    previousGroups.current = reuseScopedGroups(previousGroups.current,
      aliasGroupKeys(groupScopedMessages(newestFirst, newDividerId, blockedAuthors, localDayKey, threadLines), rowKeys));
    return previousGroups.current;
  }, [blockedAuthors, newestFirst, newDividerId, rowKeys, threadLines]);
  // Read while rendering rows (the groups change whenever these do).
  const pendingIds = useMemo(() => new Set(pending.map((message) => message.messageId)), [pending]);
  const rows = useRef({ pendingIds, rowKeys });
  rows.current = { pendingIds, rowKeys };
  const timeFormat = useMemo(() => scopedTimeFormat(localeTag), [localeTag]);
  const dayFormat = useMemo(() => scopedDayFormat(localeTag), [localeTag]);
  const dayDetailFormat = useMemo(() => scopedDayDetailFormat(localeTag), [localeTag]);
  const memberIndex = useMemo(() => scopedMemberIndex(members), [members]);
  const memberNameLookup = useMemo(() => memberNameIndex(members ?? []), [members]);
  // The colour and badge of each author's top roles (test round 1, T10).
  const memberLooks = useMemo(() => memberLookIndex(members, roles), [members, roles]);
  // F1: a member list change with the same names keeps the map, so rows see the same `naming`.
  const previousMemberNames = useRef<ReadonlyMap<string, string> | null>(null);
  const memberNames = useMemo(() => {
    const next = scopedMemberNames(members ?? []);
    const before = previousMemberNames.current;
    if (before !== null && before.size === next.size &&
      [...next].every(([accountId, name]) => before.get(accountId) === name)) return before;
    previousMemberNames.current = next;
    return next;
  }, [members]);
  const naming = useMemo(
    () => ({ localAccountId, localName, youLabel: text.authorYou, contacts, memberNames }),
    [contacts, localAccountId, localName, memberNames, text.authorYou],
  );
  const roleLabels = useMemo(() => ({ owner: text.ownerBadge, admin: text.adminBadge }), [text]);
  // Who a "@name" can name in this channel, and the names the reader is mentioned by (T22).
  // A member page that adds no name keeps the list, so the rows' mention markup stays.
  const previousNames = useRef<readonly string[]>([]);
  const mentionNames = useMemo(
    () => (previousNames.current = shareStructure(previousNames.current, [...memberNames.values()])),
    [memberNames],
  );
  const mentionSelf = useMemo(
    () =>
      [localName, memberNames.get(localAccountId)].filter(
        (name): name is string => name !== null && name !== undefined,
      ),
    [localAccountId, localName, memberNames],
  );
  // The author's colour in the look's people palette (design-system 11.3), where the look names authors by person.
  const { effective } = useAppearance();
  const { backgrounds } = useRoleSurfaces();
  const people = packPalette(effective.look).people;
  const personColor = useCallback((accountId: string) => people[fnv1a32(accountId) % people.length]?.ink, [people]);
  // F1: each author's name and look, published per account so only that author's header re-renders.
  const authorEntries = useMemo(() => {
    const entries: [string, AuthorFacts][] = [];
    for (const accountId of new Set(newestFirst.map((message) => message.authorAccountId))) {
      const author = scopedAuthor(accountId, naming);
      const roleLabel = scopedRoleLabel(accountId, memberIndex, roles, ownerAccountId, roleLabels);
      const roleIsUserText = roleLabel !== null && roleLabel !== roleLabels.owner && roleLabel !== roleLabels.admin;
      const { color, badge } = nameLookFor(memberLooks.get(accountId), effective.look, backgrounds);
      const copied = author.kind === "member" ? impersonatedFriendInLists(contacts, accountId, author.name) : null;
      const sameNameMember = author.kind === "member"
        && sameNameElsewhere(memberNameLookup, accountId, author.name) !== null;
      entries.push([accountId, { name: author.name, roleLabel, roleIsUserText, color, badge,
        copiedName: copied?.name ?? null, sameNameMember, bot: memberIndex?.get(accountId)?.automated === true,
        ai: memberIndex?.get(accountId)?.aiOperated === true }]);
    }
    return entries;
  }, [backgrounds, contacts, effective.look, memberIndex, memberLooks, memberNameLookup, naming, newestFirst, ownerAccountId, roleLabels, roles]);
  // The first paint needs the facts before the headers read them; later changes publish after it.
  const factsOwner = useRef<object>({});
  const factsPublished = useRef(false);
  if (!factsPublished.current) {
    publishAuthorFacts(spaceId, factsOwner.current, authorEntries);
    factsPublished.current = true;
  }
  useLayoutEffect(
    () => publishAuthorFacts(spaceId, factsOwner.current, authorEntries),
    [authorEntries, spaceId],
  );
  useLayoutEffect(() => () => releaseAuthorFacts(factsOwner.current), []);
  const editingGroup = scopedGroupKeyOf(groups, editingId);
  const keepMounted = useMemo(() => (editingGroup === null ? [] : [editingGroup]), [editingGroup]);
  // The edited message, read by each row: an edit starting or ending re-renders two rows.
  const [editing] = useState(() => createStore<EditingState>(() => ({ id: editingId })));
  useLayoutEffect(() => editing.setState({ id: editingId }), [editing, editingId]);

  // The blocked messages the reader showed in this channel; each run reads it on its own.
  const revealed = useMemo(() => createRevealedStore(), []);

  const renderAuthorGroup = useCallback(
    (group: ScopedMessageGroup, info: TimelineGroupInfo) => (
      <AuthorGroup
        group={group}
        highlightedKey={info.highlightedKey}
        spaceId={spaceId}
        channelId={channelId}
        channelName={channelName}
        localAccountId={localAccountId}
        timeFormat={timeFormat}
        canDeleteOthers={canDeleteOthers}
        canPin={canPin}
        canReact={canReact}
        editingStore={editing}
        rowKeys={rows.current.rowKeys}
        pendingIds={rows.current.pendingIds}
        naming={naming}
        onEdit={onEdit}
        openAuthor={openAuthor}
        onAuthorMenu={setAuthorMenu}
        personColor={personColor}
        inThread={inThread}
      />
    ),
    [
      canDeleteOthers,
      canPin,
      canReact,
      channelId,
      channelName,
      editing,
      inThread,
      localAccountId,
      naming,
      onEdit,
      openAuthor,
      personColor,
      setAuthorMenu,
      spaceId,
      timeFormat,
    ],
  );

  const renderGroup = useCallback(
    (group: ScopedTimelineGroup, info: TimelineGroupInfo) =>
      group.threadLine === true && group.messages[0]?.thread !== undefined ? (
        <ScopedThreadStartedLine thread={group.messages[0].thread} authorAccountId={group.author} naming={naming} />
      ) : group.blocked === null ? (
        renderAuthorGroup(group, info)
      ) : (
        <ScopedBlockedRun group={group} info={info} store={revealed} renderAuthorGroup={renderAuthorGroup} />
      ),
    [naming, renderAuthorGroup, revealed],
  );

  const isOwn = useCallback(
    (group: ScopedTimelineGroup) => group.blocked === null && group.author === localAccountId,
    [localAccountId],
  );

  const dayOf = useCallback(
    (group: ScopedTimelineGroup) => {
      const now = Date.now();
      const detail = scopedDayDetail(group.startedAtMs, now, dayDetailFormat);
      return {
        key: localDayKey(group.startedAtMs),
        label: scopedDayLabel(group.startedAtMs, now, dayFormat, { today: text.today, yesterday: text.yesterday }),
        ...(detail === null ? {} : { detail }),
      };
    },
    [dayDetailFormat, dayFormat, text.today, text.yesterday],
  );
  const newDivider = useMemo(
    () => ({ label: text.newMessagesDivider, read: dividerRead }),
    [dividerRead, text.newMessagesDivider],
  );
  const olderCopy = useMemo(
    () => ({ loading: text.loadingOlder, failed: text.olderFailed, retry: text.retry }),
    [text.loadingOlder, text.olderFailed, text.retry],
  );
  const newerCopy = useMemo(
    () => ({ loading: text.loadingNewer, failed: text.newerFailed, retry: text.retry }),
    [text.loadingNewer, text.newerFailed, text.retry],
  );

  const channelNameOf = useCallback(
    (id: string) => channels.find((channel) => channel.channelId === id)?.name,
    [channels],
  );
  // A member mention names the member as the timeline names its authors now (a friend's name,
  // else the member's), and opens their profile; an account it cannot name keeps the text.
  const mentionMemberName = useCallback(
    (id: string) => {
      const author = scopedAuthor(id, naming);
      if (author.kind === "id") return undefined;
      return author.kind === "self" && author.name === naming.youLabel ? undefined : author.name;
    },
    [naming],
  );
  const mentionRoleName = useCallback(
    (id: string) => roles?.find((role) => role.roleId === id)?.name,
    [roles],
  );

  // A new row from another person, named as the timeline names them; a hidden run or a
  // message with no readable text says nothing.
  const announce = useCallback(
    (group: ScopedTimelineGroup) => {
      if (group.blocked !== null) return undefined;
      const message = group.messages[group.messages.length - 1];
      if (message === undefined || message.content.kind !== "available") return undefined;
      const body = message.content.text?.trim() ?? "";
      return body === ""
        ? undefined
        : text.newMessageAnnouncement(scopedAuthor(group.author, naming).name, body);
    },
    [naming, text],
  );

  return (
    <ChannelMentionProvider onOpen={onOpenChannel} name={channelNameOf}>
    <MentionEnvironmentProvider names={mentionNames} selfNames={mentionSelf}
      memberName={mentionMemberName} onOpenMember={openAuthor} roleName={mentionRoleName}>
      <HubTimeline key={scope} scrollScope={scope}
        groups={groups}
        groupKey={groupKey}
        renderGroup={renderGroup}
        head={head}
        hasOlder={hasOlder}
        olderStatus={olderStatus}
        onLoadOlder={onLoadOlder}
        onReachNewest={onReachNewest}
        jumpLabel={text.jumpToNewest}
        newDividerKey={scopedGroupKeyOf(groups, newDividerId)}
        newDivider={newDivider}
        label={text.timelineLabel(channelName)}
        highlightKey={highlightId}
        onHighlightEnd={onHighlightEnd}
        messageCount={messageCount}
        messageKeys={messageKeys}
        isOwn={isOwn}
        dayOf={dayOf}
        olderCopy={olderCopy}
        announce={announce}
        keepMounted={keepMounted}
        hasNewer={hasNewer}
        newerStatus={newerStatus}
        onLoadNewer={onLoadNewer}
        newerCopy={newerCopy}
        onJumpToNewest={onJumpToNewest}
        onReaderRow={onReaderRow}
        followRequest={followRequest}
        subscribeToSendConfirmation={subscribeToSendConfirmation}
      />
      {authorMenu !== null && (
        <ScopedMemberContextMenu spaceId={spaceId} target={authorMenu} onClose={() => setAuthorMenu(null)} />
      )}
    </MentionEnvironmentProvider>
    </ChannelMentionProvider>
  );
});

interface EditingState {
  id: string | null;
}

/** A timeline row that reads whether it is the edited message from the timeline's editing store. */
const TimelineRow = memo(function TimelineRow({ editingStore, ...props }:
  Omit<ScopedMessageRowProps, "editing"> & { editingStore: StoreApi<EditingState> }) {
  const editing = useStore(editingStore, (state) => state.id === props.message.messageId);
  return <ScopedMessageRow {...props} editing={editing} />;
});

/**
 * F1: one author's group header. It reads that author's name and look from the per-account store,
 * so a member-list change re-renders only the authors whose facts changed.
 */
const AuthorGroup = memo(function AuthorGroup({
  group,
  highlightedKey,
  spaceId,
  channelId,
  channelName,
  localAccountId,
  timeFormat,
  canDeleteOthers,
  canPin,
  canReact,
  editingStore,
  rowKeys,
  pendingIds,
  naming,
  onEdit,
  openAuthor,
  onAuthorMenu,
  personColor,
  inThread,
}: {
  group: ScopedMessageGroup;
  highlightedKey: string | null;
  spaceId: string;
  channelId: string;
  channelName: string;
  localAccountId: string;
  timeFormat: Intl.DateTimeFormat;
  canDeleteOthers: boolean;
  canPin: boolean;
  canReact: boolean;
  editingStore: StoreApi<EditingState>;
  rowKeys: ReadonlyMap<string, string>;
  pendingIds: ReadonlySet<string>;
  naming: ScopedMessageRowProps["naming"];
  onEdit: ScopedMessageRowProps["onEdit"];
  openAuthor(accountId: string, anchor?: HTMLElement | null): void;
  onAuthorMenu(target: MemberMenuTarget): void;
  personColor(accountId: string): string | undefined;
  inThread: boolean;
}) {
  const facts = useAuthorFacts(spaceId, group.author);
  if (facts === undefined) return null;
  const own = group.author === localAccountId;
  const badge =
    facts.badge === null && facts.copiedName === null && !facts.sameNameMember && !facts.bot ? undefined : (
      <>
        {facts.bot && <BotBadge ai={facts.ai === true} />}
        {facts.copiedName !== null && <NotFriendMark friendName={facts.copiedName} />}
        {facts.copiedName === null && facts.sameNameMember && <SameNameMemberMark />}
        {facts.badge !== null && (
          <ScopedRoleBadge badge={facts.badge.icon} roleName={facts.badge.roleName} color={facts.color} />
        )}
      </>
    );
  return (
    <div
      data-scope="space-message-group"
      data-part="root"
      data-opening-post={inThread && group.messages.some(isScopedThreadStartLine) ? "" : undefined}
      style={{ "--person-color": personColor(group.author) } as CSSProperties}
      className="hub-has-scope hub-scope-space-message-group hub-has-part hub-part-root"
    >
      <HubMessageGroup
        author={{ name: facts.name, seed: group.author, roleLabel: facts.roleLabel,
          roleIsUserText: facts.roleIsUserText, color: facts.color, badge }}
        time={{ label: timeFormat.format(group.startedAtMs), dateTime: new Date(group.startedAtMs).toISOString() }}
        own={own}
        onOpenAuthor={(anchor) => openAuthor(group.author, anchor)}
        onAuthorMenu={(position, anchor) => onAuthorMenu({ accountId: group.author, position, anchor })}
      >
        {group.messages.map((message) => (
          <TimelineRow
            key={rowKeys.get(message.messageId) ?? message.messageId}
            editingStore={editingStore}
            pendingId={pendingIds.has(message.messageId) ? message.messageId : null}
            keyPendingTip={group.keyPendingStarts?.has(message.messageId) ?? false}
            spaceId={spaceId}
            channelId={channelId}
            channelName={channelName}
            message={message}
            localAccountId={localAccountId}
            timeFormat={timeFormat}
            highlighted={highlightedKey === message.messageId}
            canDeleteOthers={canDeleteOthers}
            canPin={canPin}
            canReact={canReact}
            naming={naming}
            onEdit={onEdit}
          />
        ))}
      </HubMessageGroup>
    </div>
  );
});

/** Groups whose first message was a pending row keep that row's key once confirmed (pure). */
export function aliasGroupKeys(
  groups: ScopedTimelineGroup[],
  rowKeys: ReadonlyMap<string, string>,
): ScopedTimelineGroup[] {
  if (rowKeys.size === 0) return groups;
  return groups.map((group) => {
    const alias = rowKeys.get(group.key);
    return alias === undefined ? group : { ...group, key: alias };
  });
}

function groupKey(group: ScopedTimelineGroup): string {
  return group.key;
}

function messageCount(group: ScopedTimelineGroup): number {
  return group.messages.length;
}

function messageKeys(group: ScopedTimelineGroup): readonly string[] {
  return group.messages.map((message) => message.messageId);
}
