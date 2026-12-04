import { useNavigate } from "react-router";
import { RotateCcw, TriangleAlert } from "lucide-react";
import { buildSpaceChannelRoute, productLocationState } from "../../app/router/routeDescriptors";
import {
  memo,
  useCallback,
  useEffect,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  type RefObject,
} from "react";

import { windowAttention } from "../../app/notifications/windowAttention";
import { useReadingObscured } from "../../shared/ui/overlay/useReadingObscured";
import { useStageComposer } from "../../app/shell/StageFrame";
import type { ContactSnapshot } from "../../bridge/backend";
import type { ScopedMessage } from "../../bridge/scopedMessageDto";
import type { ScopedRoleSummary } from "../../bridge/scopedRolesBridge";
import type { ScopedChannelSummary, ScopedSpaceMember } from "../../bridge/scopedSpacesBridge";
import { profilePreview } from "../../dev/PreviewProfiler";
import { useI18n } from "../../i18n/I18nProvider";
import type { ExperienceId } from "../../shared/theme/experiences";
import { useAppearance } from "../../shared/theme/useAppearance";
import { usePlaceArt } from "../../shared/ui/art/usePlaceArt";
import type { OlderStatus } from "../../shared/ui/composite/HubTimeline";
import { HubButton } from "../../shared/ui/primitive/HubButton";
import { HubEmptyState } from "../../shared/ui/primitive/HubEmptyState";
import { HubSkeleton, HubSkeletonGroup } from "../../shared/ui/primitive/HubSkeleton";
import { HubStatusStage } from "../../shared/ui/overlay/HubStatusDialog";
import { id8, TRACE_LATENCY, traceLatency } from "../../shared/trace/latencyTrace";
import type { PlaceRef } from "../../state/appearance/spaceArtStore";
import { visiblePendingRows } from "../../state/sendQueue";

import { TimelineStartDivider } from "../../shared/ui/composite/timeline/TimelineParts";
import { ScopedChannelStart } from "./ScopedChannelStart";
import { ScopedChannelTimeline } from "./ScopedChannelTimeline";
import { ScopedComposer } from "./ScopedComposer";
import { ScopedRemovedMemberNotice } from "./ScopedRemovedMemberNotice";
import {
  attachScopedChannelNewest,
  keepScopedRows,
  loadNewerScopedChannelMessages,
  loadOlderScopedChannelMessages,
  loadScopedChannelMessages,
  noteScopedReader,
  retryScopedChannelCatchingUp,
} from "./scopedChannelMessagesQuery";
import {
  pendingScopedMessage,
  scopedSendKey,
  scopedSendQueue,
  useScopedPendingRows,
  useScopedSendAliases,
  useScopedSendStatus,
} from "./scopedSendQueue";
import { markScopedChannelReadIfNewest } from "./scopedSpaceActions";
import { scopedChannelMessagesKey } from "./scopedSpaceQueryRuntime";
import { scopedSpaceQueryStore, type ScopedQueryEntry } from "./scopedSpaceQueryStore";
import { scopedListPhase } from "./scopedSpaceViewModel";
import { scopedAuthor, scopedLastEditable, scopedMemberNames, scopedNewDividerId } from "./scopedTimelineAdapter";
import { ChannelPinnedYappsStrip } from "../webxdc/PinnedYappsStrip";

/** Loading skeletons appear only after this long (design-system 10.1). */
export const SKELETON_DELAY_MS = 150;

const SKELETON_GROUPS = 8;

const NO_PENDING: readonly ScopedMessage[] = [];

/**
 * How an experience's concept draws an empty channel: Sky's welcome under a
 * window onto the place, Horizon's one-line caption above the composer; the
 * others show the `ChannelStart` block (Night's pack draws its whole empty
 * block there) (design-system 10.2).
 */
type EmptyVariant = "welcome" | "caption" | "start";
// THEME2: every look now opens an empty channel with the same compact start as a loaded one.
const EMPTY_VARIANT: Partial<Record<ExperienceId, EmptyVariant>> = {};

export interface ScopedChannelViewProps {
  /** Panel views mark read only while selected, never merely because the app is focused. */
  readEnabled?: boolean;
  placement?: "stage" | "panel";
  accountId: string;
  spaceId: string;
  spaceName: string;
  composerPlaceholder?: string;
  /** A group chat's one channel: the start greets the group, not a channel (test 0.0.1 #78). */
  group?: boolean;
  place: PlaceRef;
  channel: ScopedChannelSummary;
  /** The Space's channels the reader can see: the "#" picker and the channel chips (#220). */
  channels?: readonly ScopedChannelSummary[];
  /** Opens a channel mention where the surface owns the opening (a Canvas window); false falls back to the route. */
  onOpenChannel?(channelId: string): boolean | void;
  entry: ScopedQueryEntry | null;
  localName: string | null;
  contacts: readonly ContactSnapshot[];
  /** The Space's owner (the Owner label). */
  ownerAccountId: string | null;
  members: readonly ScopedSpaceMember[] | null;
  roles: readonly ScopedRoleSummary[] | null;
  canDeleteOthers: boolean;
  /** The reader holds `pin_messages` in this channel. */
  canPin: boolean;
  /** The reader holds `attach_files` in this channel. */
  canAttachFiles: boolean;
  /** The reader holds `manage_expressions` in this Space (sticker packs). */
  canManageExpressions?: boolean;
  /** The reader holds `manage_channels` in this Space (enabling the sticker pack). */
  canManageChannels?: boolean;
  /** The reader holds `add_reactions`. */
  canReact: boolean;
  /** A search result to jump to (its message is loaded) and highlight for 2 s. */
  highlightId: string | null;
  onHighlightEnd(messageId: string): void;
  composerRef: RefObject<HTMLTextAreaElement | null>;
}

/**
 * One text channel in the stage (design-system 10.2): the timeline over
 * P1E's `HubTimeline` with the experience's `ChannelStart` at its head
 * once the oldest page is loaded, and the composer. States: eight message
 * group skeletons while the first page loads (after 150 ms), an error with
 * Retry and its diagnostic code, a one-line notice over the top of the
 * history when a refresh failed but the page stays (it reserves nothing and
 * moves nothing), and the empty channel as its concept draws it (the
 * composer takes focus there when writable).
 *
 * The "New messages" divider goes above the messages that were unread when
 * the channel opened and fades, keeping its space until the channel is
 * left, once something newer than that has been read. Marking read happens
 * only at the timeline's newest end in an attended window. Refocusing while
 * reading history leaves arrivals unread. Remounted
 * per channel, so nothing of one channel (older-page state, the edit)
 * reaches another; the draft is kept per channel by the composer.
 *
 * The root is a chat surface (`data-chat-surface`): the skins style the
 * message composites inside any chat surface, so a direct conversation
 * looks exactly like the same look's channel.
 *
 * The messages the reader sent that the backend has not confirmed yet show
 * at the newest end as pending rows (`scopedSendQueue.ts`), until the page
 * holds them; a confirmed message keeps its pending row's key, so the row
 * stays where it is.
 *
 * The page list is a bounded window (audit FE-04, `scopedMessageWindow.ts`).
 * After paging far up it stops short of the newest message (`hasNewer`): newer
 * pages load below as the reader scrolls down, the jump pill shows the newest
 * again, nothing is marked read and no pending row shows until it does, and a
 * send shows the newest at once. The view reports the reader's top row and
 * the rows a trim must keep (the edit, a highlighted jump target), so a trim
 * never takes what the reader sees and the rows there are read again when a
 * change makes them stale (audit FE-01).
 *
 * The floating composers of some concepts sit over the history: the view
 * publishes the composer's height (`--space-composer-block`), so the
 * skins inset the history by it and a growing composer (the edit strip,
 * a send error) never covers the newest line.
 */
export const ScopedChannelView = memo(function ScopedChannelView({
  accountId,
  spaceId,
  spaceName,
  composerPlaceholder,
  group = false,
  place,
  channel,
  channels = [],
  onOpenChannel,
  entry,
  localName,
  contacts,
  ownerAccountId,
  members,
  roles,
  canDeleteOthers,
  canPin,
  canAttachFiles,
  canManageExpressions = false,
  canManageChannels = false,
  canReact,
  highlightId,
  onHighlightEnd,
  composerRef,
  readEnabled = true,
  placement = "stage",
}: ScopedChannelViewProps) {
  const { messages } = useI18n();
  const readingObscured = useReadingObscured();
  const text = messages.scopedSpaces;
  const navigate = useNavigate();
  const openChannel = useCallback((nextChannelId: string) => {
    if (onOpenChannel?.(nextChannelId) === true) return;
    void navigate(buildSpaceChannelRoute(spaceId, nextChannelId), {
      state: productLocationState(accountId),
    });
  }, [accountId, navigate, onOpenChannel, spaceId]);
  const { effective } = useAppearance();
  const channelId = channel.channelId;
  const data = entry?.kind === "messages" ? entry : null;
  const pages = useMemo(() => data?.messages ?? [], [data]);
  // The window stops short of the newest message (the reader paged far up).
  const detached = data?.hasNewer === true;
  // Which way a page is loading, if one is.
  const paging = entry?.status === "loadingMore" ? (data?.paging === "newer" ? "newer" : "older") : null;

  // The sends the backend has not confirmed yet, until the page holds them.
  const pendingRows = useScopedPendingRows(spaceId, channelId);
  const sendStatus = useScopedSendStatus();
  const sendAliases = useScopedSendAliases();
  const pageIds = useMemo(() => new Set(pages.map((message) => message.messageId)), [pages]);
  const shownRows = visiblePendingRows(pendingRows, sendStatus, pageIds);
  // Only a row coming or going changes the timeline's messages (never a status change alone).
  const shownKey = shownRows.map((row) => row.localId).join(" ");
  const pending = useMemo(
    () => shownRows.map((row) => pendingScopedMessage(row, accountId)),
    // `shownRows` follows `shownKey`.
    [accountId, shownKey],
  );
  // Pending rows belong at the newest end, which a window short of it does not show.
  const timelinePending = detached ? NO_PENDING : pending;
  useEffect(() => {
    scopedSendQueue.settle(scopedSendKey(spaceId, channelId), pageIds);
  }, [channelId, pageIds, spaceId]);

  const listPhase = scopedListPhase(entry, pages.length);
  // A first message sent into an empty channel shows at once.
  const phase = listPhase === "empty" && pending.length > 0 ? "ready" : listPhase;
  const [olderStatus, setOlderStatus] = useState<OlderStatus>("idle");
  const [editingId, setEditingId] = useState<string | null>(null);
  const lastMarked = useRef<string | null>(null);
  const atNewest = useRef(false);
  // Short of the newest message, nothing shown is the newest: nothing is marked read.
  const newestOperationId = detached ? null : (pages[0]?.createOperationId ?? null);
  useLayoutEffect(() => {
    if (!TRACE_LATENCY || newestOperationId === null) return;
    const newest = id8(newestOperationId);
    traceLatency("row.commit", { newest, visibility: document.visibilityState });
    requestAnimationFrame(() => traceLatency("row.paint", { newest }));
  }, [newestOperationId]);
  const readOnly = channel.mode === "read_only";
  useStageComposer(placement === "stage" && phase !== "error" && phase !== "catchingUp");
  // SPC-02: while the Space's first exchange is still on its way, the channel reads again every
  // few seconds in case the invalidation that ends the wait was missed. Stopped with the view.
  useEffect(() => {
    if (phase !== "catchingUp") return undefined;
    return retryScopedChannelCatchingUp(scopedSpaceQueryStore, spaceId, channelId);
  }, [channelId, phase, spaceId]);

  // What was unread when the channel opened decides the divider's place,
  // once, from the first page that arrives.
  const unreadAtOpen = useRef(channel.unreadCount);
  const [divider, setDivider] = useState<{ id: string | null; newestAtOpen: string | null; read: boolean } | null>(
    null,
  );
  useEffect(() => {
    if (divider !== null || pages.length === 0) return;
    setDivider({
      id: scopedNewDividerId(pages, unreadAtOpen.current, accountId),
      newestAtOpen: pages[0]?.createOperationId ?? null,
      read: false,
    });
  }, [accountId, divider, pages]);

  // The divider fades once something newer than what the channel opened
  // with has been read: until then the reader is still going through the
  // backlog it marks. Only while the reader looks at the window (focused and
  // visible): a message that arrives while it is minimised, in the
  // background or hidden stays unread until the reader comes back.
  const markRead = useCallback(() => {
    if (!atNewest.current || !readEnabled || readingObscured || !windowAttention.attended()) return;
    void markScopedChannelReadIfNewest(
      scopedSpaceQueryStore,
      spaceId,
      channelId,
      newestOperationId,
      lastMarked.current,
    ).then((marked) => {
      lastMarked.current = marked;
      setDivider((current) =>
        current === null || current.read || marked === null || marked === current.newestAtOpen
          ? current
          : { ...current, read: true },
      );
    });
  }, [channelId, newestOperationId, spaceId, readEnabled, readingObscured]);

  const entryStatus = entry?.status ?? null;
  const settled = entryStatus !== null && entryStatus !== "loading" && entryStatus !== "error";
  useEffect(() => {
    if (!settled) return undefined;
    markRead();
    // Refocusing reads arrivals only while the timeline remains at its newest end.
    return windowAttention.onAttended(markRead);
  }, [markRead, settled]);

  const loadOlder = useCallback(() => {
    setOlderStatus("loading");
    void loadOlderScopedChannelMessages(scopedSpaceQueryStore, spaceId, channelId).then(() => {
      const latest = scopedSpaceQueryStore.getState().entries[scopedChannelMessagesKey(spaceId, channelId)];
      setOlderStatus(latest?.status === "error" ? "error" : "idle");
    });
  }, [channelId, spaceId]);
  const [newerStatus, setNewerStatus] = useState<OlderStatus>("idle");
  const loadNewer = useCallback(() => {
    setNewerStatus("loading");
    void loadNewerScopedChannelMessages(scopedSpaceQueryStore, spaceId, channelId).then(() => {
      const latest = scopedSpaceQueryStore.getState().entries[scopedChannelMessagesKey(spaceId, channelId)];
      setNewerStatus(latest?.status === "error" ? "error" : "idle");
    });
  }, [channelId, spaceId]);
  // The jump pill while the window stops short of the newest message (the timeline follows).
  const jumpToNewest = useCallback(
    () => void attachScopedChannelNewest(scopedSpaceQueryStore, spaceId, channelId),
    [channelId, spaceId],
  );
  // A send while older messages are shown, a channel opened again on such a window (the
  // timeline opens at the bottom), a retry there: the newest messages, followed to the bottom.
  const [followToken, setFollowToken] = useState(0);
  const showNewest = useCallback(() => {
    jumpToNewest();
    setFollowToken((token) => token + 1);
  }, [jumpToNewest]);
  const retry = useCallback(() => {
    const latest = scopedSpaceQueryStore.getState().entries[scopedChannelMessagesKey(spaceId, channelId)];
    if (latest?.kind === "messages" && latest.hasNewer === true) showNewest();
    else void loadScopedChannelMessages(scopedSpaceQueryStore, spaceId, channelId);
  }, [channelId, showNewest, spaceId]);
  useLayoutEffect(() => {
    const cached = scopedSpaceQueryStore.getState().entries[scopedChannelMessagesKey(spaceId, channelId)];
    // Workspace tools can reveal an older message before mounting its conversation.
    // Keep that loaded window in a panel; ordinary channel navigation still starts newest.
    if (placement === "stage" && cached?.kind === "messages" && cached.hasNewer === true) showNewest();
  }, [channelId, showNewest, spaceId, placement]);
  const pendingCount = pendingRows.length;
  const seenPending = useRef(pendingCount);
  const detachedRef = useRef(detached);
  detachedRef.current = detached;
  useLayoutEffect(() => {
    const grew = pendingCount > seenPending.current;
    seenPending.current = pendingCount;
    if (grew && detachedRef.current) showNewest();
  }, [pendingCount, showNewest]);

  // The reader's top row: a trim keeps clear of it, and stale rows there are read again. The
  // note outlives a hidden scene (its scroll position comes back with it).
  const readerRow = useCallback(
    (messageId: string | null) => {
      atNewest.current = messageId === null;
      noteScopedReader(scopedSpaceQueryStore, spaceId, channelId, messageId);
      if (atNewest.current) markRead();
    },
    [channelId, markRead, spaceId],
  );

  const editing: ScopedMessage | null =
    editingId === null ? null : (pages.find((message) => message.messageId === editingId) ?? null);
  // The edited message left the loaded pages entirely: the edit ends.
  useEffect(() => {
    if (editingId !== null && editing === null && phase === "ready") setEditingId(null);
  }, [editing, editingId, phase]);
  // The message being edited and a highlighted jump target stay through a trim.
  useEffect(() => {
    const kept = [editingId, highlightId].filter((id): id is string => id !== null);
    keepScopedRows(scopedSpaceQueryStore, spaceId, channelId, kept);
    return () => keepScopedRows(scopedSpaceQueryStore, spaceId, channelId, []);
  }, [channelId, editingId, highlightId, spaceId]);
  const pagesRef = useRef(pages);
  pagesRef.current = pages;
  const edit = useCallback((message: ScopedMessage) => setEditingId(message.messageId), []);
  const editLast = useCallback(() => {
    const last = scopedLastEditable(pagesRef.current, accountId);
    if (last !== null) setEditingId(last.messageId);
  }, [accountId]);
  const endEdit = useCallback(() => setEditingId(null), []);

  // An empty channel's start (ScopedChannelStart, THEME2): the look's small mark and two short
  // lines. A history opens with the quiet start divider instead (owner 2026-12-04).
  const head = useMemo(
    () => (
      <ScopedChannelStart
        channel={{ id: channelId, name: channel.name }}
        space={{ id: spaceId, name: spaceName }}
        place={place}
        group={group}
      />
    ),
    [channel.name, channelId, group, place, spaceId, spaceName],
  );
  const historyStart = useMemo(
    () => (
      <TimelineStartDivider name={channel.name}
        phrase={group ? text.groupStartDivider : text.channelStartDivider} />
    ),
    [channel.name, group, text],
  );

  // An empty channel the reader can write in puts the caret in the composer.
  const emptyWritable = phase === "empty" && !readOnly;
  useEffect(() => {
    if (emptyWritable && readEnabled) composerRef.current?.focus({ preventScroll: true });
  }, [composerRef, emptyWritable, readEnabled]);

  // The composer's height, for the skins whose composer floats over the history.
  const root = useRef<HTMLDivElement>(null);
  useLayoutEffect(() => {
    const element = root.current;
    const composer = element?.querySelector<HTMLElement>('[data-scope="space-composer"][data-part="root"]');
    if (element === null || composer === null || composer === undefined) return undefined;
    const publish = () => element.style.setProperty("--space-composer-block", `${composer.offsetHeight}px`);
    publish();
    const observer = new ResizeObserver(publish);
    observer.observe(composer);
    return () => observer.disconnect();
  }, [phase]);

  const degraded =
    entry?.status === "error" && pages.length > 0 && olderStatus !== "error" && newerStatus !== "error";
  const variant = EMPTY_VARIANT[effective.experience] ?? "start";

  return (
    <div ref={root} data-scope="space-channel" data-part="root" data-phase={phase} data-chat-surface="" className="hub-has-scope hub-scope-space-channel hub-has-part hub-part-root">
      <div data-scope="space-channel" data-part="messages" className="hub-empty-body hub-has-scope hub-scope-space-channel hub-has-part hub-part-messages">
        {phase === "loading" && <ScopedChannelSkeleton />}

        {phase === "catchingUp" && (
          <div data-scope="space-channel" data-part="catching-up" className="hub-empty-region hub-has-scope hub-scope-space-channel hub-has-part hub-part-catching-up">
            <div data-scope="space-status" data-part="screen" className="hub-has-scope hub-scope-space-status hub-has-part hub-part-screen">
              <h2 data-scope="space-channel" data-part="catching-up-title" data-type="panel-title" className="hub-has-scope hub-scope-space-channel hub-has-part hub-part-catching-up-title">
                {messages.syncStatus.catchingUpTitle}
              </h2>
              <HubStatusStage step={text.catchingUpLine} />
            </div>
          </div>
        )}

        {phase === "error" && (
          <HubEmptyState
            kind="error"
            size="page"
            title={text.timelineErrorTitle}
            description={text.errorMessage(entry?.errorCode ?? null)}
            actions={
              <>
                <HubButton variant="secondary" icon={<RotateCcw aria-hidden="true" size={16} />} onClick={retry}>
                  {text.retry}
                </HubButton>
              </>
            }
          />
        )}

        {phase === "empty" && (
          <div data-scope="space-channel" data-part="empty" data-variant={variant} className="hub-empty-region hub-has-scope hub-scope-space-channel hub-has-part hub-part-empty">
            {variant === "start" ? head : <EmptyChannel variant={variant} channelName={channel.name} place={place} />}
          </div>
        )}

        {phase === "ready" && (
          <ChannelPinnedYappsStrip
            spaceId={spaceId}
            channelId={channelId}
            channelName={channel.name}
            selfName={scopedAuthor(accountId, { localAccountId: accountId, localName, youLabel: text.authorYou, contacts, memberNames: scopedMemberNames(members ?? []) }).name}
            pinnedCount={channel.pinnedCount}
            nameOf={(author) => scopedAuthor(author, { localAccountId: accountId, localName, youLabel: text.authorYou, contacts, memberNames: scopedMemberNames(members ?? []) }).name}
          />
        )}
        {phase === "ready" && profilePreview("timeline", (
          <ScopedChannelTimeline
            spaceId={spaceId}
            channelId={channelId}
            channelName={channel.name}
            channels={channels}
            onOpenChannel={openChannel}
            localAccountId={accountId}
            localName={localName}
            contacts={contacts}
            ownerAccountId={ownerAccountId}
            members={members}
            roles={roles}
            canDeleteOthers={canDeleteOthers}
            canPin={canPin}
            canReact={canReact}
            messages={pages}
            pending={timelinePending}
            rowKeys={sendAliases}
            hasOlder={data?.nextCursor !== null && data?.nextCursor !== undefined}
            olderStatus={paging === "older" ? "loading" : olderStatus}
            onLoadOlder={loadOlder}
            hasNewer={detached}
            newerStatus={paging === "newer" ? "loading" : newerStatus}
            onLoadNewer={loadNewer}
            onJumpToNewest={jumpToNewest}
            onReaderRow={readerRow}
            followToken={followToken}
            onReachNewest={markRead}
            head={historyStart}
            newDividerId={divider?.id ?? null}
            dividerRead={divider?.read ?? false}
            editingId={editingId}
            onEdit={edit}
            highlightId={highlightId}
            onHighlightEnd={onHighlightEnd}
          />
        ))}

        {degraded && (
          <p data-scope="space-channel" data-part="notice" data-type="caption" role="status" className="hub-has-scope hub-scope-space-channel hub-has-part hub-part-notice">
            <TriangleAlert aria-hidden="true" size={14} data-scope="space-channel" data-part="notice-icon" className="hub-has-scope hub-scope-space-channel hub-has-part hub-part-notice-icon" />
            <span data-scope="space-channel" data-part="notice-text" data-truncate="" className="hub-has-scope hub-scope-space-channel hub-has-part hub-part-notice-text">
              {text.timelineDegradedTitle}
            </span>
            <button type="button" data-scope="space-channel" data-part="notice-action" onClick={retry} className="hub-has-scope hub-scope-space-channel hub-has-part hub-part-notice-action">
              {text.retry}
            </button>
          </p>
        )}
      </div>

      <ScopedRemovedMemberNotice shown={channel.removedMemberMayRead} />

      {phase !== "error" && phase !== "catchingUp" && profilePreview("composer", (
        <ScopedComposer
          accountId={accountId}
          spaceId={spaceId}
          channelId={channelId}
          channelName={channel.name}
          channels={channels}
          placeholder={composerPlaceholder}
          readOnly={readOnly}
          canAttach={canAttachFiles}
          canPoll={!readOnly}
          canManageExpressions={canManageExpressions}
          canManageChannels={canManageChannels}
          members={members}
          contacts={contacts}
          localName={localName}
          editing={editing}
          onEditLast={editLast}
          onEditEnd={endEdit}
          inputRef={composerRef}
        />
      ))}
    </div>
  );
});

/** The empty channel of the concepts that draw one of their own (design-system 10.2, 11). */
function EmptyChannel({
  variant,
  channelName,
  place,
}: {
  variant: Exclude<EmptyVariant, "start">;
  channelName: string;
  place: PlaceRef;
}) {
  const { messages } = useI18n();
  const text = messages.scopedSpaces;
  if (variant === "caption") {
    return (
      <p data-scope="space-channel" data-part="empty-caption" data-type="section-label" className="hub-has-scope hub-scope-space-channel hub-has-part hub-part-empty-caption">
        {text.emptyChannelCaption}
      </p>
    );
  }
  return (
    <div data-scope="space-channel" data-part="welcome" className="hub-has-scope hub-scope-space-channel hub-has-part hub-part-welcome">
      <PlaceWindow place={place} />
      <h2 data-scope="space-channel" data-part="welcome-title" className="hub-has-scope hub-scope-space-channel hub-has-part hub-part-welcome-title">
        {text.emptyChannelWelcome(channelName)}
      </h2>
      <p data-scope="space-channel" data-part="welcome-text" data-type="body" className="hub-has-scope hub-scope-space-channel hub-has-part hub-part-welcome-text">
        {text.emptyChannelText}
      </p>
    </div>
  );
}

/** Sky's round window onto the Space's place. */
function PlaceWindow({ place }: { place: PlaceRef }) {
  const art = usePlaceArt({ place, kind: "thumb" });
  return (
    <span data-scope="space-channel" data-part="window" aria-hidden="true" className="hub-has-scope hub-scope-space-channel hub-has-part hub-part-window">
      {art.status === "url" && <img src={art.url} alt="" draggable={false} />}
    </span>
  );
}

/**
 * Eight message-group skeletons (design-system 10.2), shown only after
 * 150 ms, stacked from the bottom as the history is.
 */
function ScopedChannelSkeleton() {
  const { messages } = useI18n();
  const shown = useDelayed(true, SKELETON_DELAY_MS);
  if (!shown) return null;
  return (
    <HubSkeletonGroup label={messages.scopedSpaces.timelineLoading}>
      <span data-scope="space-channel" data-part="skeleton" className="hub-has-scope hub-scope-space-channel hub-has-part hub-part-skeleton">
        {Array.from({ length: SKELETON_GROUPS }, (_, index) => (
          <span key={index} data-scope="space-channel" data-part="skeleton-group" className="hub-has-scope hub-scope-space-channel hub-has-part hub-part-skeleton-group">
            <HubSkeleton shape="circle" />
            <span data-scope="space-channel" data-part="skeleton-lines" className="hub-has-scope hub-scope-space-channel hub-has-part hub-part-skeleton-lines">
              <HubSkeleton width="short" />
              <HubSkeleton width={index % 2 === 0 ? "long" : "medium"} />
            </span>
          </span>
        ))}
      </span>
    </HubSkeletonGroup>
  );
}

/** The stage while a Space's channel list loads: the channel view's frame with its skeletons. */
export function ScopedChannelLoading() {
  return (
    <div data-scope="space-channel" data-part="root" data-phase="loading" data-chat-surface="" className="hub-has-scope hub-scope-space-channel hub-has-part hub-part-root">
      <div data-scope="space-channel" data-part="messages" className="hub-empty-body hub-has-scope hub-scope-space-channel hub-has-part hub-part-messages">
        <ScopedChannelSkeleton />
      </div>
    </div>
  );
}

/** `value`, but true only once it has held for `delayMs` (a logic timer, cleared when it drops). */
export function useDelayed(value: boolean, delayMs: number): boolean {
  const [shown, setShown] = useState(false);
  useEffect(() => {
    if (!value) {
      setShown(false);
      return undefined;
    }
    const timer = window.setTimeout(() => setShown(true), delayMs);
    return () => window.clearTimeout(timer);
  }, [delayMs, value]);
  return shown;
}
