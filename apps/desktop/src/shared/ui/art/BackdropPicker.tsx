import { useVirtualizer } from "@tanstack/react-virtual";
import { Check, ChevronLeft, ChevronRight } from "lucide-react";
import {
  useCallback,
  useEffect,
  useId,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  type KeyboardEvent,
} from "react";

import { useI18n } from "../../../i18n/I18nProvider";
import type { PlaceRef } from "../../../state/appearance/spaceArtStore";
import type { LookId } from "../../theme/experiences";
import { HubIconButton } from "../primitive/HubButton";
import { HubDisclosure } from "../primitive/HubDisclosure";
import {
  backdropGroups,
  catalogLabel,
  type BackdropChoice,
  type BackdropSection,
} from "./catalogChoices";
import { catalogThumbnail } from "./catalogImages";

/**
 * The backdrop gallery (test 0.0.1 #33): one collapsible section per set, this look's own first
 * and open (and the section holding the current pick), each a horizontal strip of small
 * thumbnails. Memory stays bounded: a collapsed section renders nothing, and an open strip
 * renders only the cards in view (plus one per edge) while it is on screen, so a thumbnail's
 * bitmap goes with its card. Every picker uses it: the profile cover, Appearance's backdrop and
 * a Space's backdrop, on the desktop and the phone.
 */
export interface BackdropPickerProps {
  look: LookId;
  legend: string;
  value: string;
  onValueIntent(value: string): void;
  onValueChange(value: string): void;
}

/** A card's inline size and the gap between cards, in px (the strip's virtual layout). */
const CARD_SIZE = 136;
const CARD_GAP = 8;

export function BackdropPicker({ look, legend, value, onValueIntent, onValueChange }: BackdropPickerProps) {
  const title = useSectionTitle();
  const groups = useMemo(() => backdropGroups(look), [look]);
  const [open, setOpen] = useState<ReadonlySet<BackdropSection>>(() => {
    const picked = groups.find((group) => group.choices.some((choice) => choice.key === value));
    return new Set<BackdropSection>(["look", ...(picked === undefined ? [] : [picked.section])]);
  });
  const pick = useCallback((key: string) => {
    onValueIntent(key);
    onValueChange(key);
  }, [onValueIntent, onValueChange]);
  return (
    <fieldset data-scope="backdrop-picker" data-part="root"
      className="hub-has-scope hub-scope-backdrop-picker hub-has-part hub-part-root"
    >
      <legend data-scope="backdrop-picker" data-part="legend" data-type="panel-title"
        className="hub-has-scope hub-scope-backdrop-picker hub-has-part hub-part-legend"
      >
        {legend}
      </legend>
      {groups.map((group) => {
        const expanded = open.has(group.section);
        const holdsValue = group.choices.some((choice) => choice.key === value);
        return (
          <HubDisclosure key={group.section} heavy className="hub-backdrop-section" open={expanded}
            onOpenChange={(next) => setOpen((current) => {
              const updated = new Set(current);
              if (next) updated.add(group.section);
              else updated.delete(group.section);
              return updated;
            })}
            trigger={
              <span data-scope="backdrop-picker" data-part="section-title"
                className="hub-has-scope hub-scope-backdrop-picker hub-has-part hub-part-section-title"
              >
                {title(group.section)}
                <span data-scope="backdrop-picker" data-part="section-count" data-type="meta"
                  className="hub-has-scope hub-scope-backdrop-picker hub-has-part hub-part-section-count"
                >
                  {group.choices.length}
                </span>
                {holdsValue && !expanded && (
                  <Check aria-hidden="true" size={14} data-scope="backdrop-picker" data-part="section-mark"
                    className="hub-has-scope hub-scope-backdrop-picker hub-has-part hub-part-section-mark"
                  />
                )}
              </span>
            }
          >
            {expanded && (
              <BackdropStrip label={title(group.section)} choices={group.choices} value={value} onPick={pick} />
            )}
          </HubDisclosure>
        );
      })}
    </fieldset>
  );
}

/** A section's title: the gallery's own, or the set's experience name (which stays English, D4). */
function useSectionTitle(): (section: BackdropSection) => string {
  const { messages } = useI18n();
  return (section) =>
    section === "look" || section === "shared"
      ? messages.backdrops.sections[section]
      : messages.appearance.experiences[section].name;
}

/** One open section's strip: a radio group whose cards exist only while in view. */
function BackdropStrip({ label, choices, value, onPick }: {
  label: string;
  choices: readonly BackdropChoice[];
  value: string;
  onPick(key: string): void;
}) {
  const { messages } = useI18n();
  const id = useId();
  const viewport = useRef<HTMLDivElement>(null);
  const initialValue = useRef(value);
  const initialized = useRef(false);
  const pendingFocus = useRef<number | null>(null);
  const lastOffset = useRef(0);
  const [onScreen, setOnScreen] = useState(false);
  const [edges, setEdges] = useState({ start: false, end: false });
  const itemKey = useCallback((index: number) => choices[index].key, [choices]);
  const virtualizer = useVirtualizer<HTMLDivElement, HTMLButtonElement>({
    count: choices.length,
    horizontal: true,
    enabled: onScreen,
    getScrollElement: () => viewport.current,
    getItemKey: itemKey,
    estimateSize: () => CARD_SIZE,
    gap: CARD_GAP,
    overscan: 1,
    initialOffset: () => lastOffset.current,
  });

  // Off screen (scrolled away inside a long settings page or dialog) the strip renders no card.
  useEffect(() => {
    const element = viewport.current;
    if (element === null) return;
    const observer = new IntersectionObserver(([entry]) => setOnScreen(entry.isIntersecting), {
      rootMargin: "160px 0px",
    });
    observer.observe(element);
    return () => observer.disconnect();
  }, []);

  useLayoutEffect(() => {
    if (!onScreen) return;
    if (initialized.current) {
      virtualizer.scrollToOffset(lastOffset.current);
      return;
    }
    initialized.current = true;
    const selected = choices.findIndex((choice) => choice.key === initialValue.current);
    if (selected > 0) virtualizer.scrollToIndex(selected, { align: "center" });
  }, [onScreen, choices, virtualizer]);

  const updateEdges = useCallback(() => {
    const element = viewport.current;
    if (element === null) return;
    const start = element.scrollLeft > 1;
    const end = element.scrollLeft + element.clientWidth < element.scrollWidth - 1;
    setEdges((current) => (current.start === start && current.end === end ? current : { start, end }));
  }, []);
  useEffect(() => {
    const element = viewport.current;
    if (element === null) return;
    const observer = new ResizeObserver(updateEdges);
    observer.observe(element);
    return () => observer.disconnect();
  }, [updateEdges]);

  const visible = virtualizer.getVirtualItems();
  const tabStop = visible.find((item) => choices[item.index].key === value)?.index ?? visible[0]?.index;
  useLayoutEffect(() => {
    const index = pendingFocus.current;
    if (index === null) return;
    const button = viewport.current?.querySelector<HTMLButtonElement>(`[data-backdrop-index="${index}"]`);
    if (button !== null && button !== undefined) {
      pendingFocus.current = null;
      button.focus({ preventScroll: true });
    }
  }, [visible]);

  function keyDown(event: KeyboardEvent<HTMLButtonElement>, index: number) {
    const next =
      event.key === "ArrowRight" ? Math.min(choices.length - 1, index + 1)
      : event.key === "ArrowLeft" ? Math.max(0, index - 1)
      : event.key === "Home" ? 0
      : event.key === "End" ? choices.length - 1
      : null;
    if (next === null) return;
    event.preventDefault();
    pendingFocus.current = next;
    virtualizer.scrollToIndex(next, { align: "auto" });
    onPick(choices[next].key);
  }

  function page(direction: -1 | 1) {
    const element = viewport.current;
    if (element === null) return;
    element.scrollBy({ left: direction * Math.max(CARD_SIZE, element.clientWidth - CARD_SIZE), behavior: "smooth" });
  }

  return (
    <div data-scope="backdrop-picker" data-part="strip-frame"
      className="hub-has-scope hub-scope-backdrop-picker hub-has-part hub-part-strip-frame"
    >
      <div
        ref={viewport}
        id={id}
        role="radiogroup"
        aria-label={label}
        data-scope="backdrop-picker"
        data-part="strip"
        data-mobile-gesture="local"
        data-backdrop-count={choices.length}
        data-backdrop-rendered={visible.length}
        className="hub-has-scope hub-scope-backdrop-picker hub-has-part hub-part-strip"
        onScroll={(event) => {
          if (onScreen && event.currentTarget.clientWidth > 0) lastOffset.current = event.currentTarget.scrollLeft;
          updateEdges();
        }}
      >
        <div data-scope="backdrop-picker" data-part="track"
          className="hub-has-scope hub-scope-backdrop-picker hub-has-part hub-part-track"
          style={{ inlineSize: onScreen ? virtualizer.getTotalSize() : choices.length * (CARD_SIZE + CARD_GAP) - CARD_GAP }}
        >
          {visible.map((item) => {
            const choice = choices[item.index];
            const checked = choice.key === value;
            return (
              <button
                key={item.key}
                ref={virtualizer.measureElement}
                data-index={item.index}
                data-backdrop-index={item.index}
                type="button"
                role="radio"
                aria-checked={checked}
                aria-posinset={item.index + 1}
                aria-setsize={choices.length}
                tabIndex={item.index === tabStop ? 0 : -1}
                data-scope="backdrop-picker"
                data-part="card"
                data-state={checked ? "checked" : "unchecked"}
                className="hub-has-scope hub-scope-backdrop-picker hub-has-part hub-part-card"
                style={{ transform: `translate3d(${item.start}px,0,0)` }}
                onKeyDown={(event) => keyDown(event, item.index)}
                onClick={() => onPick(choice.key)}
              >
                <BackdropThumb place={choice.place} />
                {checked && (
                  <span data-scope="backdrop-picker" data-part="check" aria-hidden="true"
                    className="hub-has-scope hub-scope-backdrop-picker hub-has-part hub-part-check"
                  >
                    <Check size={14} strokeWidth={3} />
                  </span>
                )}
                <span data-scope="backdrop-picker" data-part="name" data-type="caption"
                  className="hub-has-scope hub-scope-backdrop-picker hub-has-part hub-part-name"
                >
                  {catalogLabel(choice.image, messages.backdrops)}
                </span>
              </button>
            );
          })}
        </div>
      </div>
      {edges.start && (
        <span data-scope="backdrop-picker" data-part="page" data-edge="start"
          className="hub-has-scope hub-scope-backdrop-picker hub-has-part hub-part-page"
        >
          <HubIconButton size="sm" tabIndex={-1} label={messages.backdrops.previous}
            icon={<ChevronLeft aria-hidden="true" size={16} />} onClick={() => page(-1)} />
        </span>
      )}
      {edges.end && (
        <span data-scope="backdrop-picker" data-part="page" data-edge="end"
          className="hub-has-scope hub-scope-backdrop-picker hub-has-part hub-part-page"
        >
          <HubIconButton size="sm" tabIndex={-1} label={messages.backdrops.next}
            icon={<ChevronRight aria-hidden="true" size={16} />} onClick={() => page(1)} />
        </span>
      )}
    </div>
  );
}

/** A picker card's picture: the small catalog thumbnail, loaded lazily, never softened. */
function BackdropThumb({ place }: { place: PlaceRef }) {
  return (
    <span data-scope="space-backdrop" data-part="thumb" aria-hidden="true"
      className="hub-has-scope hub-scope-space-backdrop hub-has-part hub-part-thumb"
    >
      <img src={catalogThumbnail(place.id)} loading="lazy" decoding="async" alt="" draggable={false} />
    </span>
  );
}
