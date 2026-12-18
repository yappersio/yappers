import { RotateCcw } from "lucide-react";
import { CloseIcon } from "../../shared/ui/icons/HubIcons";
import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState, type KeyboardEvent } from "react";

import { safeDiagnosticCode } from "../feedback/feedbackModel";
import { useI18n } from "../../i18n/I18nProvider";
import { HubButton, HubIconButton } from "../../shared/ui/primitive/HubButton";
import { withUserText } from "../../shared/ui/primitive/withUserText";
import { HubEmptyState } from "../../shared/ui/primitive/HubEmptyState";
import { HubSkeleton, HubSkeletonGroup } from "../../shared/ui/primitive/HubSkeleton";
import { announceMessage } from "../../shared/ui/primitive/liveAnnouncer";

import { useDelayed } from "./ScopedChannelView";
import { ScopedSearchResultRow, scopedMatchExcerpt } from "./ScopedSearchResultRow";
import type { ScopedJumpOutcome } from "./scopedSearchJump";
import { scopedSearchPhase } from "./scopedSearchModel";
import {
  loadMoreScopedSearchResults,
  loadPreviousScopedSearchResults,
  scopedSearchKey,
  scopedSearchStore,
  searchScopedChannelMessages,
  useScopedSearchQuery,
} from "./scopedSearchQuery";
import {
  scopedAuthor,
  scopedBlockedAuthors,
  scopedExcerpt,
  scopedTimeFormat,
  withRevealed,
  type ScopedAuthorNaming,
} from "./scopedTimelineAdapter";

const NONE_REVEALED: ReadonlySet<string> = new Set();

/** Loading skeletons appear only after this long (design-system 10.1). */
const SKELETON_DELAY_MS = 150;
const SKELETON_ROWS = 6;

type JumpState = {
  messageId: string;
  busy: boolean;
  outcome: Extract<ScopedJumpOutcome, "notLoaded" | "missing" | "failed"> | null;
};

export interface ScopedChannelSearchPanelProps {
  spaceId: string;
  channelId: string;
  channelName: string;
  naming: ScopedAuthorNaming;
  /** Closes the panel (and the search with it). */
  onClose(): void;
  /** Jumps the timeline to a result; resolves with the attempt's outcome. */
  onJump(messageId: string): Promise<ScopedJumpOutcome>;
  /** Escape in the list returns focus to the header's search field. */
  onReturnToField(): void;
}

/**
 * The channel search's results in the context column (design-system
 * 10.2.1), titled "Results in #name" with a close button: the prompt before
 * the first search, six row skeletons while it loads (after 150 ms), an
 * error with the diagnostic code and Retry (the same query again), the
 * empty result with the query quoted, and the results -- an arrow-key list
 * the field's Down enters -- with More results at the end, which keeps
 * focus while the next page appends above it, and "No more results" once
 * the cursor ends. The count goes to the polite live region. A blocked
 * author's result stays collapsed until the reader shows it.
 */
export function ScopedChannelSearchPanel({
  spaceId,
  channelId,
  channelName,
  naming,
  onClose,
  onJump,
  onReturnToField,
}: ScopedChannelSearchPanelProps) {
  const { localeTag, messages } = useI18n();
  const text = messages.scopedSpaces;
  const entry = useScopedSearchQuery(spaceId, channelId);
  const results = entry?.results ?? [];
  const body = useRef<HTMLDivElement>(null);
  const anchor = useRef<{ id: string; top: number } | null>(null);
  const rows = useRef<(HTMLButtonElement | null)[]>([]);
  useEffect(() => scopedSearchStore.getState().retain(scopedSearchKey(spaceId, channelId)), [spaceId, channelId]);
  // Keep the visible result under the same offset when the bounded window pages above or below.
  useLayoutEffect(() => {
    const held = anchor.current;
    anchor.current = null;
    if (held === null || body.current === null) return;
    const index = results.findIndex((message) => message.messageId === held.id);
    const row = index < 0 ? null : rows.current[index] ?? null;
    if (row === null) return;
    const offset = row.getBoundingClientRect().top - body.current.getBoundingClientRect().top;
    body.current.scrollTop += offset - held.top;
  }, [results]);
  const phase = scopedSearchPhase(
    entry === null
      ? null
      : {
          status: entry.status,
          errorCode: entry.errorCode,
          resultCount: results.length,
          hasMore: entry.nextCursor !== null,
        },
  );
  const timeFormat = useMemo(() => scopedTimeFormat(localeTag), [localeTag]);
  const [jump, setJump] = useState<JumpState | null>(null);
  const jumpGeneration = useRef(0);
  const skeletons = useDelayed(phase === "loading", SKELETON_DELAY_MS);
  // Blocked authors' results the reader showed, by message id.
  const [revealed, setRevealed] = useState<ReadonlySet<string>>(NONE_REVEALED);
  // Who is blocked comes from the contacts (a result keeps the flag it was read with).
  const blockedAuthors = useMemo(() => scopedBlockedAuthors(naming.contacts), [naming.contacts]);

  // The count, once per settled result list.
  const settledCount = entry !== null && (entry.status === "ready" || entry.status === "error") ? results.length : null;
  useEffect(() => {
    if (settledCount === null) return;
    announceMessage(text.searchResultCount(settledCount));
  }, [settledCount, entry?.query, text]);

  // A new query drops the last jump's state.
  useEffect(() => {
    jumpGeneration.current += 1;
    setJump(null);
  }, [entry?.query, entry?.requestGeneration]);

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

  function moveFocus(index: number, event: KeyboardEvent<HTMLButtonElement>) {
    const last = results.length - 1;
    let next: number | null = null;
    if (event.key === "ArrowDown") next = Math.min(last, index + 1);
    else if (event.key === "ArrowUp") next = Math.max(0, index - 1);
    else if (event.key === "Home") next = 0;
    else if (event.key === "End") next = last;
    else if (event.key === "Escape") {
      event.preventDefault();
      onReturnToField();
      return;
    }
    if (next === null) return;
    event.preventDefault();
    rows.current[next]?.focus();
  }

  const retry = () => {
    if (entry !== null) void searchScopedChannelMessages(scopedSearchStore, spaceId, channelId, entry.query);
  };

  function holdVisibleRow() {
    const container = body.current;
    if (container === null) return;
    const bounds = container.getBoundingClientRect();
    for (let index = 0; index < results.length; index += 1) {
      const row = rows.current[index];
      if (row === null || row === undefined) continue;
      const top = row.getBoundingClientRect().top;
      if (top >= bounds.top) {
        anchor.current = { id: results[index]!.messageId, top: top - bounds.top };
        return;
      }
    }
  }

  function more() {
    holdVisibleRow();
    void loadMoreScopedSearchResults(scopedSearchStore, spaceId, channelId);
  }

  function previous() {
    holdVisibleRow();
    void loadPreviousScopedSearchResults(scopedSearchStore, spaceId, channelId);
  }

  return (
    <section data-scope="space-search" data-part="root" aria-labelledby={`space-search-title-${channelId}`}
      className="hub-has-scope hub-scope-space-search hub-has-part hub-part-root"
    >
      <header data-scope="space-search" data-part="header"
        className="hub-has-scope hub-scope-space-search hub-has-part hub-part-header"
      >
        <h2 tabIndex={-1} id={`space-search-title-${channelId}`} data-scope="space-search" data-part="title" data-type="panel-title"
          className="hub-has-scope hub-scope-space-search hub-has-part hub-part-title"
        >
          {withUserText(text.searchResultsTitle(channelName), channelName)}
        </h2>
        <HubIconButton label={text.searchClose} size="sm" icon={<CloseIcon aria-hidden="true" />} onClick={onClose} />
      </header>

      <div ref={body} data-scope="space-search" data-part="body" aria-busy={phase === "loading" || undefined}
        className="hub-has-scope hub-scope-space-search hub-has-part hub-part-body"
      >
        {phase === "prompt" && <HubEmptyState kind="no-results" size="panel" description={text.searchPrompt} />}

        {phase === "loading" && skeletons && (
          <HubSkeletonGroup label={text.searching}>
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

        {phase === "error" && (
          <HubEmptyState
            kind="error"
            size="panel"
            title={text.searchResultsErrorTitle}
            description={text.errorMessage(entry?.errorCode ?? null)}
            actions={
              <>
                <code data-scope="space-search" data-part="code" data-type="micro" data-selectable=""
                  className="hub-has-scope hub-scope-space-search hub-has-part hub-part-code"
                >
                  {safeDiagnosticCode(entry?.errorCode ?? null)}
                </code>
                <HubButton
                  variant="secondary"
                  size="sm"
                  icon={<RotateCcw aria-hidden="true" size={16} />}
                  onClick={retry}
                >
                  {text.retry}
                </HubButton>
              </>
            }
          />
        )}

        {phase === "empty" && (
          <HubEmptyState
            kind="no-results"
            size="panel"
            description={text.searchResultsEmpty(entry?.query ?? "")}
          />
        )}

        {phase === "ready" && entry !== null && (
          <>
            {entry.before.length > 0 && (
              <div data-scope="space-search" data-part="previous"
                className="hub-has-scope hub-scope-space-search hub-has-part hub-part-previous"
              >
                <HubButton
                  variant="secondary"
                  size="sm"
                  state={entry.status === "loadingPrevious" ? "busy" : "idle"}
                  busyLabel={text.searchLoadingMore}
                  onClick={previous}
                >
                  {text.searchPrevious}
                </HubButton>
              </div>
            )}
            {results.length === 0 && (
              <p data-scope="space-search" data-part="none-yet" data-type="caption"
                className="hub-has-scope hub-scope-space-search hub-has-part hub-part-none-yet"
              >
                {text.searchNoneYet}
              </p>
            )}
            {results.length > 0 && (
              <ul data-scope="space-search" data-part="list" aria-label={text.searchResultsLabel(channelName)}
                className="hub-has-scope hub-scope-space-search hub-has-part hub-part-list"
              >
                {results.map((message, index) => {
                  const author = scopedAuthor(message.authorAccountId, naming);
                  const state = jump?.messageId === message.messageId ? jump : null;
                  return (
                    <ScopedSearchResultRow
                      key={message.messageId}
                      ref={(element) => {
                        rows.current[index] = element;
                      }}
                      author={author.name}
                      authorId={message.authorAccountId}
                      time={{
                        label: timeFormat.format(message.createdAtMs),
                        dateTime: new Date(message.createdAtMs).toISOString(),
                      }}
                      excerpt={scopedMatchExcerpt(scopedExcerpt(message), entry.query)}
                      busy={state?.busy ?? false}
                      outcome={state?.outcome ?? null}
                      onActivate={() => void runJump(message.messageId)}
                      onKeepLoading={() => void runJump(message.messageId)}
                      onKeyDown={(event) => moveFocus(index, event)}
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
            <div data-scope="space-search" data-part="more"
              className="hub-has-scope hub-scope-space-search hub-has-part hub-part-more"
            >
              {entry.status === "error" && (
                <p data-scope="space-search" data-part="more-error" data-type="caption" role="alert"
                  className="hub-has-scope hub-scope-space-search hub-has-part hub-part-more-error"
                >
                  {text.searchMoreFailed}
                </p>
              )}
              {entry.nextCursor !== null ? (
                <HubButton
                  variant="secondary"
                  size="sm"
                  state={entry.status === "loadingMore" ? "busy" : "idle"}
                  busyLabel={text.searchLoadingMore}
                  onClick={more}
                >
                  {text.searchMore}
                </HubButton>
              ) : (
                <p data-scope="space-search" data-part="end" data-type="caption"
                  className="hub-has-scope hub-scope-space-search hub-has-part hub-part-end"
                >
                  {text.searchNoMore}
                </p>
              )}
            </div>
          </>
        )}
      </div>
    </section>
  );
}
