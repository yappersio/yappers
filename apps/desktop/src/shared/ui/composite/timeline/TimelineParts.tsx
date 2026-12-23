// The self-contained pieces of `HubTimeline` (design-system 6.46): one group's
// list item with its dividers, the older-page band and the arrival effect
// slot. They hold no timeline state; the timeline passes everything in.

import { memo, useCallback, useLayoutEffect, useRef, type ComponentType, type ReactNode, type RefObject } from "react";

import type { DecorSlotProps } from "../../../theme/decorSlots";
import { HubButton } from "../../primitive/HubButton";
import type { OlderStatus } from "../timelineWindow";

export interface TimelineGroupInfo {
  index: number;
  /** The message key under a jump highlight inside this group, else null. */
  highlightedKey: string | null;
  /**
   * Call right before the reader's own action resizes this group (a collapsed run shown or
   * hidden): `element` stays exactly where it is on screen, and the timeline stops following
   * the newest message.
   */
  holdPosition(element: HTMLElement): void;
}

// ---------------------------------------------------------------------------
// One group in the list.

interface TimelineItemProps<G> {
  itemKey: string;
  index: number;
  first: boolean;
  newest: boolean;
  top?: number;
  setSize: number | undefined;
  group: G;
  renderGroup(group: G, info: TimelineGroupInfo): ReactNode;
  highlightedKey: string | null;
  dayLabel: string | null;
  /** The date written out beside the day's label, when the owner gives one. */
  dayDetail: string | null;
  newDivider: { label: string; read: boolean } | null;
  /** The arrival animation's name (`group-a`, `tail-b`, ...), or null. */
  arriving: string | null;
  arrivalToken: number;
  onArrivalEnd(key: string, token: number): void;
  register(key: string, element: HTMLLIElement | null): void;
  holdPosition(element: HTMLElement): void;
}

export const TimelineItem = memo(function TimelineItem<G>({
  itemKey,
  index,
  first,
  newest,
  top,
  setSize,
  group,
  renderGroup,
  highlightedKey,
  dayLabel,
  dayDetail,
  newDivider,
  arriving,
  arrivalToken,
  onArrivalEnd,
  register,
  holdPosition,
}: TimelineItemProps<G>) {
  const ref = useCallback((element: HTMLLIElement | null) => register(itemKey, element), [register, itemKey]);
  return (
    <li
      ref={ref}
      data-scope="timeline"
      data-part="item"
      data-key={itemKey}
      data-index={index}
      data-first={first || undefined}
      data-newest={newest || undefined}
      data-arrival={arriving ?? undefined}
      style={top === undefined ? undefined : { position: "absolute", insetInline: 0, insetBlockStart: top }}
      onAnimationEnd={
        arriving === null
          ? undefined
          : (event) => {
              if (event.animationName.startsWith("hub-timeline-arrive")) onArrivalEnd(itemKey, arrivalToken);
            }
      }
      aria-posinset={setSize === undefined ? undefined : index + 1}
      aria-setsize={setSize}
      className="hub-has-scope hub-scope-timeline hub-has-part hub-part-item"
    >
      {dayLabel !== null && (
        <div
          data-scope="timeline"
          data-part="date-divider"
          role="separator"
          aria-label={dayDetail === null ? dayLabel : `${dayLabel}, ${dayDetail}`}
          className="hub-has-scope hub-scope-timeline hub-has-part hub-part-date-divider"
        >
          <span data-scope="timeline" data-part="divider-label" data-type="meta" aria-hidden="true"
            className="hub-has-scope hub-scope-timeline hub-has-part hub-part-divider-label"
          >
            {dayLabel}
          </span>
          {dayDetail !== null && (
            <span data-scope="timeline" data-part="divider-detail" data-type="meta" aria-hidden="true"
              className="hub-has-scope hub-scope-timeline hub-has-part hub-part-divider-detail"
            >
              {dayDetail}
            </span>
          )}
        </div>
      )}
      {newDivider !== null && (
        <div
          data-scope="timeline"
          data-part="new-divider"
          data-read={newDivider.read ? "" : undefined}
          role="separator"
          aria-label={newDivider.label}
          className="hub-has-scope hub-scope-timeline hub-has-part hub-part-new-divider"
        >
          <span data-scope="timeline" data-part="divider-label" data-type="meta" aria-hidden="true"
            className="hub-has-scope hub-scope-timeline hub-has-part hub-part-divider-label"
          >
            {newDivider.label}
          </span>
        </div>
      )}
      {renderGroup(group, { index, highlightedKey, holdPosition })}
    </li>
  );
}) as <G>(props: TimelineItemProps<G> & { key?: string }) => ReactNode;

/** Two animation names per kind, so each new arrival restarts the CSS animation. */
export function arrivalName(token: number, kind: "group" | "tail"): string {
  return `${kind}-${token % 2 === 0 ? "a" : "b"}`;
}

export function lastOf(keys: ReadonlySet<string>): string | null {
  let last: string | null = null;
  for (const key of keys) last = key;
  return last;
}

// ---------------------------------------------------------------------------
// The page band: reserved space above the oldest message, or (`edge` "newer") below the newest
// one of a window that stops short of the newest message.

export function OlderBand({
  status,
  copy,
  onRetry,
  edge = "older",
}: {
  status: OlderStatus;
  copy: { loading: string; failed: string; retry: string };
  onRetry(): void;
  edge?: "older" | "newer";
}) {
  return (
    <div data-scope="timeline" data-part="older" data-state={status} aria-busy={status === "loading" || undefined}
      data-edge={edge === "newer" ? "newer" : undefined}
      className="hub-has-scope hub-scope-timeline hub-has-part hub-part-older"
    >
      <div data-scope="timeline" data-part="older-skeleton" aria-hidden="true"
        className="hub-has-scope hub-scope-timeline hub-has-part hub-part-older-skeleton"
      >
        {[0, 1, 2].map((row) => (
          <div key={row} data-scope="timeline" data-part="older-row"
            className="hub-has-scope hub-scope-timeline hub-has-part hub-part-older-row"
          >
            <span data-scope="timeline" data-part="older-avatar"
              className="hub-has-scope hub-scope-timeline hub-has-part hub-part-older-avatar"
            />
            <span data-scope="timeline" data-part="older-lines"
              className="hub-has-scope hub-scope-timeline hub-has-part hub-part-older-lines"
            >
              <span data-scope="timeline" data-part="older-line" data-width="short"
                className="hub-has-scope hub-scope-timeline hub-has-part hub-part-older-line"
              />
              <span data-scope="timeline" data-part="older-line" data-width={row === 1 ? "long" : "medium"}
                className="hub-has-scope hub-scope-timeline hub-has-part hub-part-older-line"
              />
            </span>
          </div>
        ))}
      </div>
      <div data-scope="timeline" data-part="older-status" role="status"
        className="hub-has-scope hub-scope-timeline hub-has-part hub-part-older-status"
      >
        {status === "loading" && (
          <span data-scope="timeline" data-part="older-loading"
            className="hub-has-scope hub-scope-timeline hub-has-part hub-part-older-loading"
          >
            {copy.loading}
          </span>
        )}
        {status === "error" && (
          <span data-scope="timeline" data-part="older-error"
            className="hub-has-scope hub-scope-timeline hub-has-part hub-part-older-error"
          >
            <span data-type="caption">{copy.failed}</span>
            <HubButton type="button" variant="secondary" size="sm" onClick={onRetry}>
              {copy.retry}
            </HubButton>
          </span>
        )}
      </div>
    </div>
  );
}

// ---------------------------------------------------------------------------
// The arrival effect slot, pointed at the arrived group.

export function ArrivalSlot({
  effect: Effect,
  elements,
  targetKey,
}: {
  effect: ComponentType<DecorSlotProps["ArrivalEffect"]>;
  elements: RefObject<Map<string, HTMLLIElement>>;
  targetKey: string | null;
}) {
  const targetRef = useRef<HTMLElement | null>(null);
  useLayoutEffect(() => {
    targetRef.current = targetKey === null ? null : (elements.current.get(targetKey) ?? null);
  }, [elements, targetKey]);
  return <Effect targetRef={targetRef} />;
}

// ---------------------------------------------------------------------------
// The history's start.

/** Stands in for the name in a catalog sentence, so the name keeps its own direction. */
const NAME_SLOT = "\u0001";

/**
 * The start of a history (decision 2026-12-04): one quiet line like a date divider, a thin rule with
 * short centred text ("Start of #rules"), in the timeline's head. It takes the date divider's
 * look in every skin. `phrase` builds the sentence, around `name` (user text) when it names it.
 */
export function TimelineStartDivider({
  name,
  phrase,
}: {
  name: string;
  phrase(name: string): string;
}) {
  const parts = phrase(NAME_SLOT).split(NAME_SLOT);
  const [before, after = ""] = parts;
  return (
    <div data-scope="timeline" data-part="date-divider" data-kind="start" role="separator"
      aria-label={phrase(name)}
      className="hub-has-scope hub-scope-timeline hub-has-part hub-part-date-divider"
    >
      <span data-scope="timeline" data-part="divider-label" data-type="meta" aria-hidden="true"
        className="hub-has-scope hub-scope-timeline hub-has-part hub-part-divider-label"
      >
        {before}
        {parts.length > 1 && <bdi data-user-text="">{name}</bdi>}
        {after}
      </span>
    </div>
  );
}
