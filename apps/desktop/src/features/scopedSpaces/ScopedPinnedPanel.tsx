import { RotateCcw } from "lucide-react";
import { CloseIcon } from "../../shared/ui/icons/HubIcons";
import { useCallback, useEffect, useMemo, useRef, useState, type KeyboardEvent } from "react";

import type { ScopedMessage } from "../../bridge/scopedMessageDto";
import { scopedPinnedMessages } from "../../bridge/scopedMessagesBridge";
import { commandErrorCode } from "../../bridge/scopedValidation";
import { useI18n } from "../../i18n/I18nProvider";
import { HubButton, HubIconButton } from "../../shared/ui/primitive/HubButton";
import { HubEmptyState } from "../../shared/ui/primitive/HubEmptyState";
import { HubSkeleton, HubSkeletonGroup } from "../../shared/ui/primitive/HubSkeleton";
import { withUserText } from "../../shared/ui/primitive/withUserText";

import { useSpaceInvalidation } from "./useSpaceInvalidation";
import { useDelayed } from "./ScopedChannelView";
import { ScopedSearchResultRow, scopedMatchExcerpt } from "./ScopedSearchResultRow";
import { appendPinnedPage, pinnedListView, pinnedPageGate } from "./scopedPinnedPages";
import type { ScopedJumpOutcome } from "./scopedSearchJump";
import {
  scopedAuthor,
  scopedBlockedAuthors,
  scopedExcerpt,
  scopedTimeFormat,
  withRevealed,
  type ScopedAuthorNaming,
} from "./scopedTimelineAdapter";

const SKELETON_DELAY_MS = 150;
const SKELETON_ROWS = 4;
const NONE_REVEALED: ReadonlySet<string> = new Set();

type PinnedState =
  | { status: "loading" }
  | {
      status: "ready";
      messages: readonly ScopedMessage[];
      nextCursor: string | null;
      more: "idle" | "loading" | "error";
    }
  | { status: "error"; errorCode: string };

type JumpState = {
  messageId: string;
  busy: boolean;
  outcome: Extract<ScopedJumpOutcome, "notLoaded" | "missing" | "failed"> | null;
};

/** #142: the copy and reader a panel uses, shared by a Space channel and a DM. */
export interface PinnedPanelSource {
  title: string;
  listLabel: string;
  empty: string;
  loading: string;
  errorTitle: string;
  more: string;
  moreFailed: string;
  load(before?: string): Promise<{ messages: readonly ScopedMessage[]; nextCursor: string | null }>;
}

export interface ScopedPinnedPanelProps {
  spaceId: string;
  channelId: string;
  channelName: string;
  /** The channel summary's pinned count: a change refetches the list. */
  pinnedCount: number;
  naming: ScopedAuthorNaming;
  onClose(): void;
  /** Jumps the timeline to a pinned message; resolves with the attempt's outcome. */
  onJump(messageId: string): Promise<ScopedJumpOutcome>;
  /** #142: a DM's own copy and reader; without it, the Space channel's. */
  source?: PinnedPanelSource;
}

/**
 * A channel's pinned messages in the context column (ADR 0055 plan slice
 * S42d, owner decision 76), opened from the channel header's Pinned button:
 * every pin, newest first, a page at a time as `scoped_pinned_messages` reads them, with
 * "Show more" while older pins remain.
 * Each row is the search result's (author, time, the start of the text) and
 * jumps the timeline to its message; arrow keys move between rows. It
 * shares the search panel's anatomy (`space-search`, `data-panel="pins"`),
 * so every look draws it as its own results panel; a blocked author's pin
 * stays collapsed until the reader shows it. States: row skeletons
 * after 150 ms, an error with Retry, the empty list. The list is read again
 * when its pinned count changes or its messages are invalidated.
 */
export function ScopedPinnedPanel({
  spaceId,
  channelId,
  channelName,
  pinnedCount,
  naming,
  onClose,
  onJump,
  source,
}: ScopedPinnedPanelProps) {
  const { localeTag, messages } = useI18n();
  const text = messages.scopedSpaces;
  const copy = {
    title: source?.title ?? text.pinnedPanelTitle(channelName),
    close: text.pinnedClose,
    listLabel: source?.listLabel ?? text.pinnedListLabel(channelName),
    empty: source?.empty ?? text.pinnedEmpty,
    loading: source?.loading ?? text.pinnedLoading,
    errorTitle: source?.errorTitle ?? text.pinnedErrorTitle,
    more: source?.more ?? text.pinnedMore,
    moreFailed: source?.moreFailed ?? text.pinnedMoreFailed,
    loadingMore: text.pinnedLoadingMore,
  };
  const load = source?.load;
  const loadRef = useRef(load);
  loadRef.current = load;
  const [state, setState] = useState<PinnedState>({ status: "loading" });
  const [attempt, setAttempt] = useState(0);
  const [jump, setJump] = useState<JumpState | null>(null);
  const jumpGeneration = useRef(0);
  // Bumped by every fresh read, so a "Show more" answer for an older list is dropped.
  const listGeneration = useRef(0);
  // The older page being read: a second click before the panel re-renders sends nothing.
  const [pageGate] = useState(pinnedPageGate);
  const rows = useRef<(HTMLButtonElement | null)[]>([]);
  const timeFormat = useMemo(() => scopedTimeFormat(localeTag), [localeTag]);
  const skeletons = useDelayed(state.status === "loading", SKELETON_DELAY_MS);
  // Blocked authors' pins the reader showed, by message id.
  const [revealed, setRevealed] = useState<ReadonlySet<string>>(NONE_REVEALED);
  // Who is blocked comes from the contacts (a result keeps the flag it was read with).
  const blockedAuthors = useMemo(() => scopedBlockedAuthors(naming.contacts), [naming.contacts]);

  const refresh = useRef(() => {});
  const refreshing = useRef(false);
  useEffect(() => {
    let live = true, running = false, again = false;
    async function read() {
      if (running) { again = true; return; }
      running = true;
      refreshing.current = true;
      do {
        again = false;
        listGeneration.current += 1;
        try {
          const response = loadRef.current
            ? await loadRef.current()
            : await scopedPinnedMessages(spaceId, channelId);
          if (live) setState({ status: "ready", ...response, more: "idle" });
        } catch (error) {
          if (live) setState({ status: "error", errorCode: commandErrorCode(error) });
        }
      } while (live && again);
      running = false;
      if (live) refreshing.current = false;
    }
    refresh.current = () => void read();
    return () => {
      live = false;
      listGeneration.current += 1;
      refreshing.current = false;
      refresh.current = () => {};
    };
  }, [channelId, spaceId]);
  useEffect(() => { refresh.current(); }, [attempt, pinnedCount, channelId, spaceId]);
  useSpaceInvalidation(spaceId, () => refresh.current(), channelId);

  const loadMore = useCallback(() => {
    if (refreshing.current || state.status !== "ready" ||
        state.nextCursor === null || state.more === "loading") return;
    const cursor = state.nextCursor;
    if (!pageGate.begin(cursor)) return;
    const generation = listGeneration.current;
    const list = { messages: state.messages, nextCursor: cursor };
    setState({ ...state, more: "loading" });
    const page = loadRef.current
      ? loadRef.current(cursor)
      : scopedPinnedMessages(spaceId, channelId, cursor);
    void page.then(
      (page) => {
        if (generation !== listGeneration.current) return;
        setState({ status: "ready", ...appendPinnedPage(list, page), more: "idle" });
      },
      () => {
        if (generation !== listGeneration.current) return;
        setState({ status: "ready", ...list, more: "error" });
      },
    ).finally(() => pageGate.end(cursor));
  }, [channelId, pageGate, spaceId, state]);

  const runJump = useCallback(
    async (messageId: string) => {
      jumpGeneration.current += 1;
      const mine = jumpGeneration.current;
      setJump({ messageId, busy: true, outcome: null });
      const outcome = await onJump(messageId);
      if (mine !== jumpGeneration.current) return;
      setJump({
        messageId,
        busy: false,
        outcome: outcome === "notLoaded" || outcome === "missing" || outcome === "failed" ? outcome : null,
      });
    },
    [onJump],
  );

  function moveFocus(index: number, count: number, event: KeyboardEvent<HTMLButtonElement>) {
    let next: number | null = null;
    if (event.key === "ArrowDown") next = Math.min(count - 1, index + 1);
    else if (event.key === "ArrowUp") next = Math.max(0, index - 1);
    else if (event.key === "Home") next = 0;
    else if (event.key === "End") next = count - 1;
    if (next === null) return;
    event.preventDefault();
    rows.current[next]?.focus();
  }

  const titleId = `space-pins-title-${channelId}`;
  return (
    <section data-scope="space-search" data-part="root" data-panel="pins" aria-labelledby={titleId}
      className="hub-has-scope hub-scope-space-search hub-has-part hub-part-root"
    >
      <header data-scope="space-search" data-part="header"
        className="hub-has-scope hub-scope-space-search hub-has-part hub-part-header"
      >
        <h2 id={titleId} data-scope="space-search" data-part="title" data-type="panel-title"
          className="hub-has-scope hub-scope-space-search hub-has-part hub-part-title"
        >
          {withUserText(copy.title, channelName)}
        </h2>
        <HubIconButton label={copy.close} size="sm" icon={<CloseIcon aria-hidden="true" />} onClick={onClose} />
      </header>

      <div data-scope="space-search" data-part="body" aria-busy={state.status === "loading" || undefined}
        className="hub-has-scope hub-scope-space-search hub-has-part hub-part-body"
      >
        {state.status === "loading" && skeletons && (
          <HubSkeletonGroup label={copy.loading}>
            {Array.from({ length: SKELETON_ROWS }, (_, index) => (
              <span key={index} data-scope="space-search" data-part="skeleton-row"
                className="hub-has-scope hub-scope-space-search hub-has-part hub-part-skeleton-row"
              >
                <HubSkeleton width="short" />
                <HubSkeleton width="long" />
              </span>
            ))}
          </HubSkeletonGroup>
        )}

        {state.status === "error" && (
          <HubEmptyState
            kind="error"
            size="panel"
            title={copy.errorTitle}
            description={text.errorMessage(state.errorCode)}
            actions={
              <HubButton
                variant="secondary"
                size="sm"
                icon={<RotateCcw aria-hidden="true" size={16} />}
                onClick={() => {
                  setState({ status: "loading" });
                  setAttempt((count) => count + 1);
                }}
              >
                {text.retry}
              </HubButton>
            }
          />
        )}

        {state.status === "ready" && pinnedListView(state).empty && (
          <HubEmptyState kind="no-results" size="panel" description={copy.empty} />
        )}

        {state.status === "ready" && state.messages.length > 0 && (
          <ul data-scope="space-search" data-part="list" aria-label={copy.listLabel}
            className="hub-has-scope hub-scope-space-search hub-has-part hub-part-list"
          >
            {state.messages.map((message, index, all) => {
              const current = jump?.messageId === message.messageId ? jump : null;
              return (
                <ScopedSearchResultRow
                  key={message.messageId}
                  ref={(element) => {
                    rows.current[index] = element;
                  }}
                  author={scopedAuthor(message.authorAccountId, naming).name}
                  authorId={message.authorAccountId}
                  time={{
                    label: timeFormat.format(message.createdAtMs),
                    dateTime: new Date(message.createdAtMs).toISOString(),
                  }}
                  excerpt={scopedMatchExcerpt(scopedExcerpt(message), "")}
                  busy={current?.busy ?? false}
                  outcome={current?.outcome ?? null}
                  onActivate={() => void runJump(message.messageId)}
                  onKeepLoading={() => void runJump(message.messageId)}
                  onKeyDown={(event) => moveFocus(index, all.length, event)}
                  blocked={
                    blockedAuthors.has(message.authorAccountId)
                      ? {
                          shown: revealed.has(message.messageId),
                          onToggle: () =>
                            setRevealed((current) =>
                              withRevealed(current, [message.messageId], !current.has(message.messageId)),
                            ),
                        }
                      : null
                  }
                />
              );
            })}
          </ul>
        )}

        {state.status === "ready" && pinnedListView(state).more && (
          <div data-scope="space-search" data-part="more"
            className="hub-has-scope hub-scope-space-search hub-has-part hub-part-more"
          >
            {state.more === "error" && (
              <p data-scope="space-search" data-part="more-error" data-type="caption" role="alert"
                className="hub-has-scope hub-scope-space-search hub-has-part hub-part-more-error"
              >
                {copy.moreFailed}
              </p>
            )}
            <HubButton
              variant="secondary"
              size="sm"
              state={state.more === "loading" ? "busy" : "idle"}
              busyLabel={copy.loadingMore}
              onClick={loadMore}
            >
              {copy.more}
            </HubButton>
          </div>
        )}
      </div>
    </section>
  );
}
