import { anatomyProps } from "../../../shared/ui/anatomy";
// The shared-content panel (test round 1, T23), as Telegram's: a panel from the right of a
// conversation with Media, Files and Links tabs, a search over what is read, and the lists paged on
// their cursor as the reader scrolls. The same panel serves a DM and a Space channel; each hands it
// its `SharedContent` (what has been read, `sharedContentController.ts`) and draws its rows.
//
// It keeps the results panels' anatomy for the header (`space-search`), so every look draws it as
// its own pins and results. Each tab stays mounted while hidden, so it keeps its place when the
// reader comes back; a tab reads its first page on the first visit. Under a list an observer asks
// for the next page when the end nears; a list that has stopped asking by itself says so and
// offers "Keep looking", and a failed page offers Try again -- nothing repeats by itself.

import { ArrowLeft, RotateCcw } from "lucide-react";
import { useEffect, useId, useMemo, useRef, useState, type KeyboardEvent, type ReactNode } from "react";
import { useStore } from "zustand";

import { useContextEscape } from "../../../app/shell/contextEscape";
import { ContextLeading } from "../../../app/shell/contextLeading";
import { useI18n } from "../../../i18n/I18nProvider";
import { HubButton, HubIconButton } from "../../../shared/ui/primitive/HubButton";
import { withUserText } from "../../../shared/ui/primitive/withUserText";
import { HubEmptyState } from "../../../shared/ui/primitive/HubEmptyState";
import { HubSearchField } from "../../../shared/ui/primitive/HubSearchField";
import { HubSkeleton, HubSkeletonGroup } from "../../../shared/ui/primitive/HubSkeleton";
import { HubSpinner } from "../../../shared/ui/primitive/HubSpinner";
import { HubTabs } from "../../../shared/ui/primitive/HubTabs";

import {
  sharedListFooter,
  sharedListView,
  type SharedContent,
} from "./sharedContentController";
import {
  SHARED_CONTENT_KINDS,
  visibleSharedRows,
  type SharedContentKind,
  type SharedRow,
} from "./sharedContentModel";

/** Loading skeletons appear only after this long (design-system 10.1). */
const SKELETON_DELAY_MS = 150;
const SKELETON_ROWS = 6;
/** The next page is asked for while the list's end is this far below the fold. */
const LOOK_AHEAD = "0px 0px 240px 0px";

export type SharedScope = "dm" | "channel" | "group";

export interface SharedContentPanelProps<Row extends SharedRow<unknown, unknown>> {
  scope: SharedScope;
  title: string;
  /** The user-written name inside `title` (a channel's, a person's), drawn as typed. */
  titleName?: string;
  content: SharedContent<Row>;
  /** One row of a tab: a tile in Media, a row in the others. */
  renderRow(row: Row, layout: "tile" | "row"): ReactNode;
  /** Rows the panel never shows (`SharedContentOptions.hidden`: the same predicate). */
  hidden?(row: Row): boolean;
  /** Back to the column's own view (a DM's profile, a channel's members); Escape does the same. */
  onBack(): void;
}

export function SharedContentPanel<Row extends SharedRow<unknown, unknown>>({
  scope,
  title,
  titleName,
  content,
  renderRow,
  hidden,
  onBack,
}: SharedContentPanelProps<Row>) {
  const { messages } = useI18n();
  const text = messages.sharedContent;
  const titleId = useId();
  const active = useStore(content.store, (state) => state.active);
  const query = useStore(content.store, (state) => state.query);
  useContextEscape(() => {
    onBack();
    return true;
  });

  // The first tab reads its first page as the panel opens.
  useEffect(() => {
    content.select(content.store.getState().active);
  }, [content]);

  const labels: Record<SharedContentKind, string> = { media: text.media, files: text.files, links: text.links };
  const back = (
    <HubIconButton
      label={scope === "dm" ? text.backToProfile : scope === "group" ? text.backToChat : text.backToMembers}
      size="sm"
      icon={<ArrowLeft aria-hidden="true" />}
      data-shared-part="back"
      onClick={onBack}
    />
  );

  return (
    <section data-scope="shared-content" data-part="root" data-shared-scope={scope} aria-labelledby={titleId} className="hub-has-scope hub-scope-shared-content hub-has-part hub-part-root">
      {/* One header row: Back, then the title. In the overlay sheet, whose header already titles
          the panel and closes the sheet, Back moves to that row's start and this header steps
          aside (shared-content.css). */}
      <header data-scope="space-search" data-part="header" className="hub-has-scope hub-scope-space-search hub-has-part hub-part-header">
        <ContextLeading>{back}</ContextLeading>
        {back}
        <h2 id={titleId} data-scope="space-search" data-part="title" data-type="panel-title" className="hub-has-scope hub-scope-space-search hub-has-part hub-part-title">
          {withUserText(title, titleName)}
        </h2>
      </header>
      <div data-scope="shared-content" data-part="search" className="hub-has-scope hub-scope-shared-content hub-has-part hub-part-search">
        <HubSearchField
          value={query}
          onValueChange={content.setQuery}
          clearLabel={text.clearSearch}
          label={text.searchLabel(active)}
          placeholder={text.searchPlaceholder(active)}
        />
      </div>
      <HubTabs
        label={text.tabsLabel}
        closeLabel={() => ""}
        value={active}
        onValueChange={(value) => {
          const kind = SHARED_CONTENT_KINDS.find((candidate) => candidate === value);
          if (kind !== undefined) content.select(kind);
        }}
        items={SHARED_CONTENT_KINDS.map((kind) => ({
          id: kind,
          label: labels[kind],
          content: (
            <SharedKindList
              kind={kind}
              scope={scope}
              content={content}
              renderRow={renderRow}
              hidden={hidden}
            />
          ),
        }))}
      />
    </section>
  );
}

/** The skeleton waits a moment, so a page that arrives at once never flashes one. */
function useSkeletonDelay(loading: boolean): boolean {
  const [shown, setShown] = useState(false);
  useEffect(() => {
    if (!loading) {
      setShown(false);
      return undefined;
    }
    const timer = window.setTimeout(() => setShown(true), SKELETON_DELAY_MS);
    return () => window.clearTimeout(timer);
  }, [loading]);
  return shown;
}

/** Arrow keys move between a list's main buttons; Home and End go to its ends. */
function moveFocus(event: KeyboardEvent<HTMLElement>): void {
  const forward = event.key === "ArrowDown" || event.key === "ArrowRight";
  const back = event.key === "ArrowUp" || event.key === "ArrowLeft";
  if (!forward && !back && event.key !== "Home" && event.key !== "End") return;
  const buttons = Array.from(
    event.currentTarget.querySelectorAll<HTMLElement>(
      '[data-scope="shared-item"][data-part="primary"]',
    ),
  );
  const at = buttons.findIndex((button) => button === document.activeElement);
  if (at < 0) return;
  const last = buttons.length - 1;
  const step = Math.min(last, Math.max(0, at + (forward ? 1 : -1)));
  const next = event.key === "Home" ? 0 : event.key === "End" ? last : step;
  event.preventDefault();
  buttons[next]?.focus();
}

function SharedKindList<Row extends SharedRow<unknown, unknown>>({
  kind,
  scope,
  content,
  renderRow,
  hidden,
}: {
  kind: SharedContentKind;
  scope: SharedScope;
  content: SharedContent<Row>;
  renderRow(row: Row, layout: "tile" | "row"): ReactNode;
  hidden?(row: Row): boolean;
}) {
  const { messages } = useI18n();
  const text = messages.sharedContent;
  const state = useStore(content.store, (held) => held.kinds[kind]);
  const query = useStore(content.store, (held) => held.query);
  // A hidden row (a blocked author's) is read and kept, and only left out of the draw: an
  // unblock brings it back without reading again.
  const unhidden = useMemo(
    () => (hidden === undefined ? state.rows : state.rows.filter((row) => !hidden(row))),
    [state.rows, hidden],
  );
  const rows = useMemo(() => visibleSharedRows(unhidden, query), [unhidden, query]);
  const view = sharedListView(state, rows.length, unhidden.length);
  const footer = sharedListFooter(state, rows.length);
  const skeletons = useSkeletonDelay(view.kind === "loading");
  const layout = kind === "media" ? "tile" : "row";
  const body = useRef<HTMLDivElement>(null);
  const sentinel = useRef<HTMLDivElement>(null);

  // Infinite scroll: whenever the list settles with more to read, an observer waits for its end to
  // come near. A new observer reports at once, so a page that did not fill the panel asks for the next.
  useEffect(() => {
    const node = sentinel.current;
    const root = body.current;
    if (footer !== "sentinel" || node === null || root === null) return undefined;
    const observer = new IntersectionObserver(
      (entries) => {
        if (entries.some((entry) => entry.isIntersecting)) content.loadMore(kind);
      },
      { root, rootMargin: LOOK_AHEAD },
    );
    observer.observe(node);
    return () => observer.disconnect();
  }, [content, footer, kind, state.rows.length, state.status]);

  const keepLooking = (
    <HubButton variant="secondary" size="sm" onClick={() => content.loadMore(kind, { force: true })}>
      {text.keepLooking}
    </HubButton>
  );

  return (
    <div
      ref={body}
      data-scope="shared-list"
      data-part="body"
      data-kind={kind}
      aria-busy={state.status === "loading" || state.status === "more" || undefined} className="hub-has-scope hub-scope-shared-list hub-has-part hub-part-body"
    >
      {view.kind === "loading" && skeletons && (
        <HubSkeletonGroup label={text.loading}>
          <span data-scope="shared-list" data-part="skeleton" data-layout={layout} className="hub-has-scope hub-scope-shared-list hub-has-part hub-part-skeleton">
            {Array.from({ length: SKELETON_ROWS }, (_, index) => (
              <span key={index} data-scope="shared-list" data-part="skeleton-item" className="hub-has-scope hub-scope-shared-list hub-has-part hub-part-skeleton-item">
                <HubSkeleton width="short" />
                <HubSkeleton width="long" />
              </span>
            ))}
          </span>
        </HubSkeletonGroup>
      )}

      {view.kind === "failed" && (
        <HubEmptyState
          kind="error"
          size="panel"
          title={text.errorTitle}
          description={messages.dmFiles.errorMessage(state.errorCode ?? "")}
          actions={
            <HubButton
              variant="secondary"
              size="sm"
              icon={<RotateCcw aria-hidden="true" size={16} />}
              onClick={() => content.retry(kind)}
            >
              {text.retry}
            </HubButton>
          }
        />
      )}

      {view.kind === "empty" && (
        <HubEmptyState
          kind="no-results"
          size="panel"
          title={text.emptyTitle(kind)}
          description={text.emptyDetail(kind, scope)}
          actions={view.more && footer === "stalled" ? keepLooking : undefined}
        />
      )}

      {view.kind === "no-match" && (
        <HubEmptyState
          kind="no-results"
          size="panel"
          description={text.noMatch(query.trim())}
          actions={view.more && footer === "stalled" ? keepLooking : undefined}
        />
      )}

      {view.kind === "rows" && (
        <ul
          {...anatomyProps("ul", {
"data-scope": "shared-list",
"data-part": kind === "media" ? "grid" : "list",
"aria-label": text.listLabel(kind),
"onKeyDown": moveFocus
})}
        >
          {rows.map((row) => (
            <li key={row.key} data-scope="shared-list" data-part="entry" className="hub-has-scope hub-scope-shared-list hub-has-part hub-part-entry">
              {renderRow(row, layout)}
            </li>
          ))}
        </ul>
      )}

      <div data-scope="shared-list" data-part="footer" className="hub-has-scope hub-scope-shared-list hub-has-part hub-part-footer">
        {footer === "looking" && (
          <p data-scope="shared-list" data-part="looking" data-type="caption" role="status" className="hub-has-scope hub-scope-shared-list hub-has-part hub-part-looking">
            <HubSpinner size={16} />
            <span>{text.lookingOlder}</span>
          </p>
        )}
        {footer === "failed" && (
          <>
            <p data-scope="shared-list" data-part="more-error" data-type="caption" role="alert" className="hub-has-scope hub-scope-shared-list hub-has-part hub-part-more-error">
              {text.moreFailed}
            </p>
            <HubButton variant="secondary" size="sm" onClick={() => content.retry(kind)}>
              {text.retry}
            </HubButton>
          </>
        )}
        {footer === "stalled" && view.kind === "rows" && keepLooking}
        {footer === "sentinel" && (
          <div ref={sentinel} data-scope="shared-list" data-part="sentinel" aria-hidden="true" className="hub-has-scope hub-scope-shared-list hub-has-part hub-part-sentinel" />
        )}
        {footer === "end" && (
          <p data-scope="shared-list" data-part="end" data-type="caption" className="hub-has-scope hub-scope-shared-list hub-has-part hub-part-end">
            {text.end(scope)}
          </p>
        )}
      </div>
    </div>
  );
}
