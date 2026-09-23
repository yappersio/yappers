import { Search } from "lucide-react";
import { useEffect, useState, type FormEvent } from "react";

import { formatDateTime } from "../../i18n/format";
import { useI18n } from "../../i18n/I18nProvider";
import { CloseIcon } from "../../shared/ui/icons/HubIcons";
import { HubButton, HubIconButton } from "../../shared/ui/primitive/HubButton";
import { HubEmptyState } from "../../shared/ui/primitive/HubEmptyState";
import { HubSkeleton } from "../../shared/ui/primitive/HubSkeleton";

import { ScopedMessageRow } from "./ScopedMessageRow";
import { scopedSearchPhase } from "./scopedSearchModel";
import {
  clearScopedSearch,
  loadMoreScopedSearchResults,
  scopedSearchStore,
  searchScopedChannelMessages,
  useScopedSearchQuery,
} from "./scopedSearchQuery";

/**
 * A per-channel search panel opened from the channel view (ADR 0055 plan
 * slice S7b2d, brief item 1): a query field, results rendered read-only
 * with the existing message row, and a "more results" action that follows
 * the backend's own cursor. `ScopedChannelView` renders this in place of
 * `ScopedChannelTimeline` while open, and unmounts it on close -- this
 * component's own cleanup effect below drops its cached search entry at
 * that point, so a closed-then-reopened panel (or a panel reopened for a
 * different channel) always starts from `"prompt"`, never stale results.
 */
export function ScopedChannelSearchPanel({
  accountId,
  spaceId,
  channelId,
  channelName,
  onClose,
}: {
  accountId: string;
  spaceId: string;
  channelId: string;
  channelName: string;
  onClose(): void;
}) {
  const { localeTag, messages } = useI18n();
  const [queryInput, setQueryInput] = useState("");
  const [rejection, setRejection] = useState<
    "empty" | "too_long" | "control_characters" | null
  >(null);
  const entry = useScopedSearchQuery(spaceId, channelId);
  const phase = scopedSearchPhase(
    entry === null
      ? null
      : { status: entry.status, errorCode: entry.errorCode, resultCount: entry.results.length },
  );

  useEffect(() => {
    return () => clearScopedSearch(scopedSearchStore, spaceId, channelId);
  }, [spaceId, channelId]);

  async function handleSubmit(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    const result = await searchScopedChannelMessages(scopedSearchStore, spaceId, channelId, queryInput);
    setRejection(result.ok ? null : result.reason);
  }

  return (
    <div className="scoped-channel-search-panel">
      <header className="scoped-side-panel-header">
        <h2>
          <Search aria-hidden="true" size={16} />
          {messages.scopedSpaces.searchPanelTitle}
        </h2>
        <HubIconButton label={messages.scopedSpaces.searchClose} size="compact" onClick={onClose}>
          <CloseIcon aria-hidden="true" size={15} />
        </HubIconButton>
      </header>

      <form className="scoped-search-form" onSubmit={(event) => void handleSubmit(event)}>
        <label className="hub-visually-hidden" htmlFor="scoped-search-query-input">
          {messages.scopedSpaces.searchQueryLabel}
        </label>
        <input
          id="scoped-search-query-input"
          type="text"
          value={queryInput}
          placeholder={messages.scopedSpaces.searchQueryPlaceholder(channelName)}
          disabled={entry?.status === "loading"}
          onChange={(event) => {
            setQueryInput(event.target.value);
            setRejection(null);
          }}
        />
        <HubButton type="submit" variant="primary" size="compact" busy={entry?.status === "loading"}>
          {entry?.status === "loading" ? messages.scopedSpaces.searching : messages.scopedSpaces.searchSubmit}
        </HubButton>
      </form>
      {rejection !== null && (
        <p className="scoped-search-error" role="alert">
          {messages.scopedSpaces.searchQueryRejectionMessage(rejection)}
        </p>
      )}

      {phase === "prompt" && (
        <p className="scoped-search-prompt">{messages.scopedSpaces.searchPrompt}</p>
      )}

      {phase === "loading" && (
        <div className="scoped-search-loading" role="status" aria-label={messages.scopedSpaces.searching}>
          <HubSkeleton shape="line" width="long" />
          <HubSkeleton shape="line" width="medium" />
        </div>
      )}

      {phase === "error" && (
        <HubEmptyState
          title={messages.scopedSpaces.searchResultsErrorTitle}
          description={messages.scopedSpaces.errorMessage(entry?.errorCode ?? null)}
        >
          <HubButton
            type="button"
            size="compact"
            onClick={() =>
              void searchScopedChannelMessages(scopedSearchStore, spaceId, channelId, entry?.query ?? queryInput)
            }
          >
            {messages.scopedSpaces.retry}
          </HubButton>
        </HubEmptyState>
      )}

      {phase === "empty" && (
        <HubEmptyState description={messages.scopedSpaces.searchResultsEmpty} />
      )}

      {phase === "ready" && entry !== null && (
        <ol
          className="scoped-search-results"
          aria-label={messages.scopedSpaces.searchResultsLabel(channelName)}
        >
          {entry.results.map((result) => (
            <ScopedMessageRow
              key={result.messageId}
              accountId={accountId}
              spaceId={spaceId}
              channelId={channelId}
              message={result}
              timestamp={formatDateTime(result.createdAtMs, localeTag)}
              readOnly
            />
          ))}
        </ol>
      )}

      {entry !== null && entry.nextCursor !== null && (
        <HubButton
          type="button"
          variant="quiet"
          size="compact"
          className="scoped-search-more"
          busy={entry.status === "loadingMore"}
          disabled={entry.status === "loadingMore"}
          onClick={() => void loadMoreScopedSearchResults(scopedSearchStore, spaceId, channelId)}
        >
          {entry.status === "loadingMore" ? messages.scopedSpaces.searchLoadingMore : messages.scopedSpaces.searchMore}
        </HubButton>
      )}
    </div>
  );
}
