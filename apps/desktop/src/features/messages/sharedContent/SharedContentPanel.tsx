import { defaultRangeExtractor, useVirtualizer } from "@tanstack/react-virtual";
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
import { useEffect, useLayoutEffect, useId, useMemo, useRef, useState, type KeyboardEvent, type ReactNode } from "react";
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
  /**
   * One kind only, inside another surface's own tabs (the group info dialog, test 0.0.1 #74): the
   * search and that kind's list, with no header, Back or tabs of the panel's own.
   */
  kind?: SharedContentKind;
  /**
   * Back to the column's own view (a DM's profile, a channel's members); Escape does the same.
   * Absent when the panel is a Canvas window of its own: it has no column view to go back to, so
   * it shows no Back and takes no step of the context column's Escape.
   */
  onBack?(): void;
}

export function SharedContentPanel<Row extends SharedRow<unknown, unknown>>({
  scope,
  title,
  titleName,
  content,
  renderRow,
  hidden,
  kind,
  onBack,
}: SharedContentPanelProps<Row>) {
  const { messages } = useI18n();
  const text = messages.sharedContent;
  const titleId = useId();
  const active = useStore(content.store, (state) => state.active);
  const query = useStore(content.store, (state) => state.query);
  useContextEscape(() => {
    if (kind !== undefined || onBack === undefined) return false;
    onBack();
    return true;
  });

  // The first tab (or the one kind shown) reads its first page as the panel opens.
  useEffect(() => {
    content.select(kind ?? content.store.getState().active);
  }, [content, kind]);

  const labels: Record<SharedContentKind, string> = { media: text.media, files: text.files, links: text.links };
  const back = onBack !== undefined && (
    <HubIconButton
      label={scope === "dm" ? text.backToProfile : scope === "group" ? text.backToChat : text.backToMembers}
      size="sm"
      icon={<ArrowLeft aria-hidden="true" />}
      data-shared-part="back"
      onClick={onBack}
    />
  );

  const search = (
    <div data-scope="shared-content" data-part="search" className="hub-has-scope hub-scope-shared-content hub-has-part hub-part-search">
      <HubSearchField
        value={query}
        onValueChange={content.setQuery}
        clearLabel={text.clearSearch}
        label={text.searchLabel(active)}
        placeholder={text.searchPlaceholder(active)}
      />
    </div>
  );
  if (kind !== undefined) {
    return (
      <section data-scope="shared-content" data-part="root" data-shared-scope={scope} data-embedded="" aria-label={labels[kind]} className="hub-has-scope hub-scope-shared-content hub-has-part hub-part-root">
        {search}
        <SharedKindList kind={kind} scope={scope} content={content} renderRow={renderRow} hidden={hidden} />
      </section>
    );
  }

  return (
    <section data-scope="shared-content" data-part="root" data-shared-scope={scope} aria-labelledby={titleId} className="hub-has-scope hub-scope-shared-content hub-has-part hub-part-root">
      {/* One header row: Back, then the title. In the overlay sheet, whose header already titles
          the panel and closes the sheet, Back moves to that row's start and this header steps
          aside (shared-content.css). */}
      <header data-scope="space-search" data-part="header" className="hub-has-scope hub-scope-space-search hub-has-part hub-part-header">
        {back && <ContextLeading>{back}</ContextLeading>}
        {back}
        <h2 id={titleId} data-scope="space-search" data-part="title" data-type="panel-title" className="hub-has-scope hub-scope-space-search hub-has-part hub-part-title">
          {withUserText(title, titleName)}
        </h2>
      </header>
      {search}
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
  const list = useRef<HTMLUListElement>(null);
  const [geometry, setGeometry] = useState({ columns: 1, width: 0, gap: 0, origin: 0 });
  const [focused, setFocused] = useState<string | null>(null);
  const pendingFocus = useRef<string | null>(null);
  const anchor = useRef<{ key: string; offset: number } | null>(null);
  const previousRows = useRef(rows);
  const windowed = rows.length > 40;
  const focusedIndex = rows.findIndex(row => row.key === focused);
  const virtualizer = useVirtualizer<HTMLDivElement, HTMLLIElement>({
    count: rows.length, enabled: windowed,
    getScrollElement: () => body.current,
    getItemKey: index => rows[index]!.key,
    estimateSize: () => kind === "media" ? 146 : 72,
    lanes: geometry.columns, gap: geometry.gap, scrollMargin: geometry.origin,
    overscan: 4, initialRect: { width: 320, height: 700 },
    rangeExtractor: range => {
      const indexes = defaultRangeExtractor(range);
      if (focusedIndex >= 0 && !indexes.includes(focusedIndex)) indexes.push(focusedIndex);
      return indexes.sort((a, b) => a - b);
    },
  });
  useLayoutEffect(() => {
    const node = list.current, root = body.current;
    if (!node || !root) return;
    const measure = () => {
      if (node.clientWidth === 0) return;
      const css = getComputedStyle(node);
      const columns = kind === "media" ? css.gridTemplateColumns.split(" ").length : 1;
      const next = { columns, width: node.clientWidth, gap: parseFloat(css.rowGap) || 0,
        origin: node.getBoundingClientRect().top - root.getBoundingClientRect().top + root.scrollTop };
      setGeometry(old => Object.keys(next).every(key => next[key as keyof typeof next] === old[key as keyof typeof old]) ? old : next);
    };
    measure(); const observer = new ResizeObserver(measure);
    observer.observe(node); observer.observe(root);
    return () => observer.disconnect();
  }, [kind, view.kind, state.startPage]);
  useLayoutEffect(() => { virtualizer.measure(); }, [geometry.columns, geometry.width, geometry.gap]);
  useLayoutEffect(() => {
    if (previousRows.current === rows) return;
    previousRows.current = rows;
    const held = anchor.current;
    if (!held || !windowed) return;
    const index = rows.findIndex(row => row.key === held.key);
    const offset = index < 0 ? undefined : virtualizer.getOffsetForIndex(index, "start");
    if (offset) virtualizer.scrollToOffset(Math.max(0, offset[0] - held.offset));
  }, [rows, windowed, virtualizer]);
  function rememberAnchor() {
    const root = body.current;
    if (!root) return;
    const top = root.getBoundingClientRect().top;
    for (const node of root.querySelectorAll<HTMLElement>("[data-shared-key]")) {
      if (node.getBoundingClientRect().bottom > top) {
        anchor.current = { key: node.dataset.sharedKey!, offset: node.getBoundingClientRect().top - top }; break;
      }
    }
  }
  function moveFocus(event: KeyboardEvent<HTMLElement>) {
    const button = document.activeElement;
    if (!(button instanceof HTMLElement) || !button.matches('[data-scope="shared-item"][data-part="primary"]')) return;
    const key = button.closest<HTMLElement>("[data-shared-key]")?.dataset.sharedKey;
    const index = rows.findIndex(row => row.key === key);
    const step = event.key === "ArrowDown" ? geometry.columns : event.key === "ArrowUp" ? -geometry.columns
      : event.key === "ArrowRight" ? 1 : event.key === "ArrowLeft" ? -1 : 0;
    if (index < 0 || (!step && event.key !== "Home" && event.key !== "End")) return;
    event.preventDefault();
    const next = event.key === "Home" ? 0 : event.key === "End" ? rows.length - 1
      : Math.max(0, Math.min(rows.length - 1, index + step));
    const nextKey = rows[next]!.key;
    pendingFocus.current = nextKey; setFocused(nextKey);
    if (windowed) virtualizer.scrollToIndex(next, { align: "auto" });
    for (const node of list.current?.querySelectorAll<HTMLElement>("[data-shared-key]") ?? []) {
      if (node.dataset.sharedKey === nextKey) {
        node.querySelector<HTMLElement>('[data-part="primary"]')?.focus(); pendingFocus.current = null; break;
      }
    }
  }
  const visible = windowed ? virtualizer.getVirtualItems().map(item => ({ row: rows[item.index]!, item }))
    : rows.map(row => ({ row, item: null }));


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
      onScroll={rememberAnchor}
      data-scope="shared-list"
      data-part="body"
      data-kind={kind}
      aria-busy={state.status === "loading" || state.status === "more" || undefined} className="hub-has-scope hub-scope-shared-list hub-has-part hub-part-body"
    >
      {state.startPage > 0 && <HubButton variant="secondary" size="sm"
        disabled={state.status === "more" || state.status === "error"} onClick={() => content.loadPrevious(kind)}>
        {text.newerItems}
      </HubButton>}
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
          ref={list}
          data-windowed={windowed || undefined}
          style={windowed ? { height: virtualizer.getTotalSize() } : undefined}
          onFocusCapture={event => setFocused((event.target as HTMLElement).closest<HTMLElement>("[data-shared-key]")?.dataset.sharedKey ?? null)}
          onBlurCapture={event => { if (!event.currentTarget.contains(event.relatedTarget)) setFocused(null); }}
          {...anatomyProps("ul", {
"data-scope": "shared-list",
"data-part": kind === "media" ? "grid" : "list",
"aria-label": text.listLabel(kind),
"onKeyDown": moveFocus
})}
        >
          {visible.map(({ row, item }) => (
            <li key={row.key} data-shared-key={row.key} data-index={item?.index}
              data-virtual={item !== null || undefined}
              ref={node => {
                if (item !== null) virtualizer.measureElement(node);
                if (node && pendingFocus.current === row.key) {
                  pendingFocus.current = null; node.querySelector<HTMLElement>('[data-part="primary"]')?.focus();
                }
              }}
              style={item === null ? undefined : {
                width: (geometry.width - (geometry.columns - 1) * geometry.gap) / geometry.columns,
                insetInlineStart: item.lane * (geometry.width + geometry.gap) / geometry.columns,
                transform: `translateY(${item.start - geometry.origin}px)`,
              }}
              data-scope="shared-list" data-part="entry" className="hub-has-scope hub-scope-shared-list hub-has-part hub-part-entry">
              {renderRow(row, layout)}
            </li>
          ))}
        </ul>
      )}

      <div data-scope="shared-list" data-part="footer" className="hub-has-scope hub-scope-shared-list hub-has-part hub-part-footer">
        {footer === "looking" && (
          <p data-scope="shared-list" data-part="looking" data-type="caption" role="status" className="hub-has-scope hub-scope-shared-list hub-has-part hub-part-looking">
            <HubSpinner size={16} />
            <span>{state.readingPrevious ? text.loading : text.lookingOlder}</span>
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
