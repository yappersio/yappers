import { forwardRef, useCallback, useId, useRef, type ForwardedRef, type KeyboardEvent } from "react";

import { useI18n } from "../../i18n/I18nProvider";
import { userTextLang } from "../../shared/theme/userTextLang";
import { HubButton } from "../../shared/ui/primitive/HubButton";

import { ScopedBlockedBar } from "./ScopedBlockedNotice";
import { useNameLook } from "./ScopedRoleName";
import type { ScopedJumpOutcome } from "./scopedSearchJump";

/** How many user-perceived characters an excerpt keeps before the first match. */
const LEAD_CHARACTERS = 36;

export interface ScopedMatchExcerpt {
  /** An ellipsis precedes `before` (the text was cut). */
  cut: boolean;
  before: string;
  match: string;
  after: string;
}

const graphemes = new Intl.Segmenter(undefined, { granularity: "grapheme" });

/**
 * The backend's search fold (`normalize_search_text` in hub-app's
 * `scoped_room/search.rs`): compatibility decomposition (NFKD), combining
 * marks dropped, lowercase. Whitespace runs are collapsed by the callers.
 */
function fold(text: string): string {
  return text.normalize("NFKD").replace(/\p{M}/gu, "").toLowerCase();
}

/**
 * The excerpt around the first match of `query` in `text` (design-system
 * 10.2.1): the text and the query fold as the backend's matching does
 * (ligatures, full-width letters, accents, case, doubled spaces), the match
 * keeps its original spelling, and every cut falls between user-perceived
 * characters (an emoji sequence stays whole); the lead starts at a word. No
 * match (the backend matched something the fold cannot see) gives the
 * text's start.
 */
export function scopedMatchExcerpt(text: string, query: string): ScopedMatchExcerpt {
  const source = text.replace(/\s+/gu, " ").trim();
  const needle = fold(query).split(/\s+/u).filter((part) => part.length > 0).join(" ");
  const clusters = Array.from(graphemes.segment(source), (part) => part.segment);
  // The folded text, and for each of its code units the cluster it came from.
  let folded = "";
  const owner: number[] = [];
  clusters.forEach((cluster, index) => {
    const piece = /^\s+$/u.test(cluster) ? " " : fold(cluster);
    folded += piece;
    for (let unit = 0; unit < piece.length; unit += 1) owner.push(index);
  });
  const hit = needle.length === 0 ? -1 : folded.indexOf(needle);
  if (hit < 0) return { cut: false, before: source, match: "", after: "" };
  const first = owner[hit];
  const last = owner[hit + needle.length - 1];
  // Cut the lead at a word start when the lead has one, never mid-word.
  let start = Math.max(0, first - LEAD_CHARACTERS);
  if (start > 0 && !/\s/u.test(clusters[start - 1])) {
    const space = clusters.slice(start, first).findIndex((cluster) => /\s/u.test(cluster));
    if (space >= 0) start += space + 1;
  }
  return {
    cut: start > 0,
    before: clusters.slice(start, first).join(""),
    match: clusters.slice(first, last + 1).join(""),
    after: clusters.slice(last + 1).join(""),
  };
}

export interface ScopedSearchResultRowProps {
  author: string;
  /** The author's account: its roles' colour and badge draw the name (test round 1, T10). */
  authorId: string;
  time: { label: string; dateTime: string };
  excerpt: ScopedMatchExcerpt;
  /** The jump runs: the row is busy. */
  busy: boolean;
  /** The last jump's outcome when it could not show the message. */
  outcome: Extract<ScopedJumpOutcome, "notLoaded" | "missing" | "failed"> | null;
  onActivate(): void;
  onKeepLoading(): void;
  onKeyDown(event: KeyboardEvent<HTMLButtonElement>): void;
  /**
   * The message's author is someone the reader blocked (plan slice S40): the
   * row collapses to "1 message from someone you blocked" until shown; null
   * for anyone else.
   */
  blocked: { shown: boolean; onToggle(): void } | null;
}

/**
 * One search result (design-system 10.2.1): author (the timeline's naming
 * rule), time in the meta role, and at most two lines of excerpt with the
 * match drawn as `<mark>`. Activating it jumps the timeline; while older
 * pages load the row is busy, and a message further back than the loaded
 * history says so in the row's reserved line with "Keep loading". A blocked
 * author's message is the collapsed row alone until the reader shows it;
 * the ref (the list's arrow keys) is then the Show button's. Shown, Down on
 * Hide reaches the result itself, and Up on the result reaches Hide.
 */
export const ScopedSearchResultRow = forwardRef<HTMLButtonElement, ScopedSearchResultRowProps>(
  function ScopedSearchResultRow(
    { author, authorId, time, excerpt, busy, outcome, onActivate, onKeepLoading, onKeyDown, blocked },
    ref,
  ) {
    const { messages } = useI18n();
    const text = messages.scopedSpaces;
    const look = useNameLook(authorId);
    const bodyId = useId();
    const hideRef = useRef<HTMLButtonElement>(null);
    const rowRef = useRef<HTMLButtonElement | null>(null);
    const setRow = useCallback(
      (element: HTMLButtonElement | null) => {
        rowRef.current = element;
        assignRef(ref, element);
      },
      [ref],
    );
    if (blocked !== null && !blocked.shown) {
      return (
        <li data-scope="space-search-result" data-part="root" data-blocked=""
          className="hub-has-scope hub-scope-space-search-result hub-has-part hub-part-root"
        >
          <ScopedBlockedBar
            ref={ref}
            count={1}
            shown={false}
            onToggle={blocked.onToggle}
            onKeyDown={onKeyDown}
          />
        </li>
      );
    }
    return (
      <li
        data-scope="space-search-result"
        data-part="root"
        data-busy={busy ? "" : undefined}
        data-blocked={blocked === null ? undefined : ""}
        className="hub-has-scope hub-scope-space-search-result hub-has-part hub-part-root"
      >
        {blocked !== null && (
          <ScopedBlockedBar
            ref={hideRef}
            count={1}
            shown
            controls={bodyId}
            onToggle={blocked.onToggle}
            onKeyDown={(event) => {
              if (event.key !== "ArrowDown") {
                onKeyDown(event);
                return;
              }
              event.preventDefault();
              rowRef.current?.focus();
            }}
          />
        )}
        <button
          id={bodyId}
          ref={setRow}
          type="button"
          data-scope="space-search-result"
          data-part="row"
          aria-busy={busy || undefined}
          onClick={onActivate}
          onKeyDown={(event) => {
            if (blocked === null || event.key !== "ArrowUp") {
              onKeyDown(event);
              return;
            }
            event.preventDefault();
            hideRef.current?.focus();
          }}
          className="hub-has-scope hub-scope-space-search-result hub-has-part hub-part-row"
        >
          <span data-scope="space-search-result" data-part="header"
            className="hub-has-scope hub-scope-space-search-result hub-has-part hub-part-header"
          >
            <span
              data-scope="space-search-result"
              data-part="author"
              data-type="author"
              data-truncate=""
              lang={userTextLang(author)}
              style={look.style}
              className="hub-has-scope hub-scope-space-search-result hub-has-part hub-part-author"
            >
              {author}
            </span>
            {look.badge}
            <time data-scope="space-search-result" data-part="time" data-type="meta" dateTime={time.dateTime}
              className="hub-has-scope hub-scope-space-search-result hub-has-part hub-part-time"
            >
              {time.label}
            </time>
          </span>
          <span data-scope="space-search-result" data-part="excerpt" data-type="body" dir="auto"
            className="hub-has-scope hub-scope-space-search-result hub-has-part hub-part-excerpt"
          >
            {excerpt.cut && "\u2026"}
            {excerpt.before}
            {excerpt.match.length > 0 && (
              <mark data-scope="space-search-result" data-part="match"
                className="hub-has-scope hub-scope-space-search-result hub-has-part hub-part-match"
              >
                {excerpt.match}
              </mark>
            )}
            {excerpt.after}
          </span>
        </button>
        <span data-scope="space-search-result" data-part="message" data-type="caption" role="status"
          className="hub-has-scope hub-scope-space-search-result hub-has-part hub-part-message"
        >
          {outcome === "notLoaded" && (
            <>
              {text.searchJumpFurther}{" "}
              <HubButton variant="link" size="xs" onClick={onKeepLoading}>
                {text.searchKeepLoading}
              </HubButton>
            </>
          )}
          {outcome === "missing" && text.searchJumpMissing}
          {outcome === "failed" && text.searchJumpFailed}
        </span>
      </li>
    );
  },
);

function assignRef<T>(ref: ForwardedRef<T>, value: T | null): void {
  if (typeof ref === "function") ref(value);
  else if (ref !== null) ref.current = value;
}
