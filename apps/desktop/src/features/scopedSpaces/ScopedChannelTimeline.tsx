import { Fragment, memo, useCallback, useMemo, useState, type CSSProperties, type ReactNode } from "react";

import type { ContactSnapshot } from "../../bridge/backend";
import type { ScopedMessage } from "../../bridge/scopedMessageDto";
import type { ScopedRoleSummary } from "../../bridge/scopedRolesBridge";
import type { ScopedSpaceMember } from "../../bridge/scopedSpacesBridge";
import { useI18n } from "../../i18n/I18nProvider";
import { packPalette } from "../../shared/theme/packRegistry";
import { useAppearance } from "../../shared/theme/useAppearance";
import { fnv1a32 } from "../../shared/ui/art/seed";
import { HubMessageGroup } from "../../shared/ui/composite/HubMessageGroup";
import { HubTimeline, type OlderStatus, type TimelineGroupInfo } from "../../shared/ui/composite/HubTimeline";
import { localDayKey } from "../../shared/ui/composite/messageGrouping";

import { ScopedBlockedBar } from "./ScopedBlockedNotice";
import { ScopedMessageRow } from "./ScopedMessageRow";
import {
  groupScopedMessages,
  scopedAuthor,
  scopedBlockedRunOf,
  scopedBlockedRunShown,
  scopedDayDetail,
  scopedDayDetailFormat,
  scopedDayFormat,
  scopedDayLabel,
  scopedGroupKeyOf,
  scopedMemberIndex,
  scopedMemberNames,
  scopedRoleLabel,
  scopedTimeFormat,
  withRevealed,
  type ScopedMessageGroup,
  type ScopedTimelineGroup,
} from "./scopedTimelineAdapter";

const NONE_REVEALED: ReadonlySet<string> = new Set();

export interface ScopedChannelTimelineProps {
  spaceId: string;
  channelId: string;
  channelName: string;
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
  /** The reader holds `add_reactions`. */
  canReact: boolean;
  /** The store's page list, newest first. */
  messages: readonly ScopedMessage[];
  hasOlder: boolean;
  olderStatus: OlderStatus;
  onLoadOlder(): void;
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
  localAccountId,
  localName,
  contacts,
  ownerAccountId,
  members,
  roles,
  canDeleteOthers,
  canReact,
  messages: pages,
  hasOlder,
  olderStatus,
  onLoadOlder,
  onReachNewest,
  head,
  newDividerId,
  dividerRead,
  editingId,
  onEdit,
  highlightId,
  onHighlightEnd,
}: ScopedChannelTimelineProps) {
  const { localeTag, messages } = useI18n();
  const text = messages.scopedSpaces;
  const groups = useMemo(() => groupScopedMessages(pages, newDividerId), [pages, newDividerId]);
  const timeFormat = useMemo(() => scopedTimeFormat(localeTag), [localeTag]);
  const dayFormat = useMemo(() => scopedDayFormat(localeTag), [localeTag]);
  const dayDetailFormat = useMemo(() => scopedDayDetailFormat(localeTag), [localeTag]);
  const memberIndex = useMemo(() => scopedMemberIndex(members), [members]);
  const memberNames = useMemo(() => scopedMemberNames(members ?? []), [members]);
  const naming = useMemo(
    () => ({ localAccountId, localName, youLabel: text.authorYou, contacts, memberNames }),
    [contacts, localAccountId, localName, memberNames, text.authorYou],
  );
  const roleLabels = useMemo(() => ({ owner: text.ownerBadge, admin: text.adminBadge }), [text]);
  // The author's colour in the look's people palette (design-system 11.3), where the look names authors by person.
  const { effective } = useAppearance();
  const people = packPalette(effective.look).people;
  const personColor = useCallback((accountId: string) => people[fnv1a32(accountId) % people.length]?.ink, [people]);
  // Sky keeps the tick in its own column; the other concepts write it after the text.
  const metaPlacement = effective.experience === "sky" ? "end" : "inline";
  const editingGroup = scopedGroupKeyOf(groups, editingId);
  const keepMounted = useMemo(() => (editingGroup === null ? [] : [editingGroup]), [editingGroup]);

  // The blocked messages the reader showed, by id. A jump to one shows its run at once (adjusted
  // while rendering, so the timeline finds the row it scrolls to).
  const [revealed, setRevealed] = useState<ReadonlySet<string>>(NONE_REVEALED);
  const [revealedFor, setRevealedFor] = useState<string | null>(null);
  if (highlightId !== revealedFor) {
    setRevealedFor(highlightId);
    const run = scopedBlockedRunOf(groups, highlightId);
    if (run !== null) setRevealed((current) => withRevealed(current, messageKeys(run), true));
  }
  const toggleRun = useCallback((group: ScopedTimelineGroup, shown: boolean) => {
    setRevealed((current) => withRevealed(current, messageKeys(group), shown));
  }, []);

  const renderAuthorGroup = useCallback(
    (group: ScopedMessageGroup, info: TimelineGroupInfo) => {
      const author = scopedAuthor(group.author, naming);
      const own = group.author === localAccountId;
      const roleLabel = scopedRoleLabel(group.author, memberIndex, roles, ownerAccountId, roleLabels);
      return (
        <div
          data-scope="space-message-group"
          data-part="root"
          style={{ "--person-color": personColor(group.author) } as CSSProperties}
        >
          <HubMessageGroup
            author={{ name: author.name, seed: group.author, roleLabel }}
            time={{ label: timeFormat.format(group.startedAtMs), dateTime: new Date(group.startedAtMs).toISOString() }}
            own={own}
          >
            {group.messages.map((message) => (
              <ScopedMessageRow
                key={message.messageId}
                spaceId={spaceId}
                channelId={channelId}
                channelName={channelName}
                message={message}
                localAccountId={localAccountId}
                time={{
                  label: timeFormat.format(message.createdAtMs),
                  dateTime: new Date(message.createdAtMs).toISOString(),
                }}
                editing={message.messageId === editingId}
                highlighted={info.highlightedKey === message.messageId}
                canDeleteOthers={canDeleteOthers}
                canReact={canReact}
                naming={naming}
                onEdit={onEdit}
                metaPlacement={metaPlacement}
              />
            ))}
          </HubMessageGroup>
        </div>
      );
    },
    [
      canDeleteOthers,
      canReact,
      channelId,
      channelName,
      editingId,
      localAccountId,
      memberIndex,
      metaPlacement,
      naming,
      onEdit,
      ownerAccountId,
      personColor,
      roleLabels,
      roles,
      spaceId,
      timeFormat,
    ],
  );

  const renderGroup = useCallback(
    (group: ScopedTimelineGroup, info: TimelineGroupInfo) => {
      if (group.blocked === null) return renderAuthorGroup(group, info);
      const shown = scopedBlockedRunShown(group, revealed);
      const bodyId = `blocked-run-${group.key}`;
      return (
        <div data-scope="blocked-messages" data-part="root" data-state={shown ? "open" : "closed"}>
          <ScopedBlockedBar
            count={group.messages.length}
            shown={shown}
            controls={bodyId}
            onToggle={() => toggleRun(group, !shown)}
          />
          {shown && (
            <div id={bodyId} data-scope="blocked-messages" data-part="body">
              {group.blocked.map((authorGroup) => (
                <Fragment key={authorGroup.key}>{renderAuthorGroup(authorGroup, info)}</Fragment>
              ))}
            </div>
          )}
        </div>
      );
    },
    [renderAuthorGroup, revealed, toggleRun],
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

  return (
    <HubTimeline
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
      announce={text.newMessagesAnnouncement}
      keepMounted={keepMounted}
    />
  );
});

function groupKey(group: ScopedTimelineGroup): string {
  return group.key;
}

function messageCount(group: ScopedTimelineGroup): number {
  return group.messages.length;
}

function messageKeys(group: ScopedTimelineGroup): readonly string[] {
  return group.messages.map((message) => message.messageId);
}
