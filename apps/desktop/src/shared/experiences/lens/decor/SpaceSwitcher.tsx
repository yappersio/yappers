// Aperture's lens row (design-system 4.3 "Lens row", 9.5; the mockup's
// `.lensrow`, `.lens`): every Space is a camera lens onto its own place, in
// a row at the top of the sidebar. A lens is a 2 px brushed metal ring
// around graphite glass; its picture is the place at the mockup's lens
// framing, softened and desaturated until the lens is hovered or current,
// when the sharp picture fades in (opacity) and, on hover, scales 1.12. The
// current lens is 42 px (the others 34) with the red index dot under it;
// a change of Space grows the new lens from its old size and lets the
// lenses it moves glide to their places on the spring (FLIP, from indices,
// no layout read). Mentions carry a red count, unread messages an ink dot,
// live voice a green dot; a refreshing Space's lens has a dashed ring
// turning around it (static under reduced motion). Groups are lenses with a
// folder glyph; `+` creates, the link joins, "+N" opens the hidden ones.
//
// Behaviour is the host's: every item spreads `useSwitcherItem` on its one
// focusable element (roving focus, keys, activation, prepare on hover, the
// context menu). Only whole items show: the row measures what fits in its
// own width (a ResizeObserver callback, never inside a commit), keeps a
// prefix and the current Space, and reports the rest.

import { Folder, Link2, Plus, RotateCcw } from "lucide-react";
import { useLayoutEffect, useRef, useState } from "react";
import { useStore } from "zustand";

import { overflowingItems } from "../../../../app/shell/decor-defaults/SpaceSwitcher";
import { useSwitcherItem } from "../../../../app/shell/useSwitcherItem";
import { useI18n } from "../../../../i18n/I18nProvider";
import { appliedAppearanceStore } from "../../../theme/applyAppearance";
import { useDecor, type SpaceSwitcherProps } from "../../../theme/decorSlots";
import { userTextLang } from "../../../theme/userTextLang";
import { HubHoverCard } from "../../../ui/overlay/HubHoverCard";
import { portalStore } from "../../../ui/portal/portalStore";
import { HubButton } from "../../../ui/primitive/HubButton";
import { HubSkeleton } from "../../../ui/primitive/HubSkeleton";
import { HubTooltip } from "../../../ui/primitive/HubTooltip";
import { placeFramings } from "../art/renderPlace";
import { LENS_SPRING, LENS_SPRING_MS, SYNC_TURN_MS } from "../portal/curves";
import { Aperture } from "./aperture";

const SKELETON_ITEMS = 4;
/** The lenses' boxes (`.lens`: 34 px, the current one 42) and their 2 px metal ring. */
export const LENS_PX = 34;
export const CURRENT_LENS_PX = 42;
export const RING_PX = 2;
/** How much wider the current lens's box is than the others'. */
const CURRENT_GROWTH = CURRENT_LENS_PX - LENS_PX;

function formatCount(value: number): string {
  return value > 99 ? "99+" : String(value);
}

/** The glass of a Space's lens: its place at the lens framing, soft under sharp. */
function LensGlass({ item, size }: { item: Extract<SpaceSwitcherProps["items"][number], { kind: "space" }>; size: number }) {
  const glass = size - 2 * RING_PX;
  const framings = placeFramings(item.place);
  return (
    <span data-scope="switcher" data-part="glass">
      {item.syncing === null && (
        <Aperture place={item.place} w={glass} h={glass} width={framings.lens.k * glass} f={framings.lens.f} soft part="lens" />
      )}
    </span>
  );
}

/** The refreshing ring: a dashed arc turning around the lens (functional; static under reduced motion). */
function SyncRing({ turning }: { turning: boolean }) {
  const ring = useRef<SVGSVGElement>(null);
  const reduced = useStore(appliedAppearanceStore, (state) => state.effective.motion === "reduced");
  useLayoutEffect(() => {
    if (reduced || !turning || ring.current === null) return undefined;
    const spin = ring.current.animate([{ transform: "rotate(0deg)" }, { transform: "rotate(360deg)" }], {
      duration: SYNC_TURN_MS,
      iterations: Infinity,
    });
    return () => spin.cancel();
  }, [reduced, turning]);
  return (
    <svg ref={ring} data-scope="switcher" data-part="sync-ring" viewBox="0 0 50 50" focusable="false" aria-hidden="true">
      <circle cx="25" cy="25" r="23.5" pathLength="100" strokeDasharray="64 100" />
    </svg>
  );
}

function SwitcherEntry({ props, index }: { props: SpaceSwitcherProps; index: number }) {
  const bindings = useSwitcherItem(props, index);
  const [anchor, setAnchor] = useState<HTMLButtonElement | null>(null);
  const Peek = useDecor("SpacePeek");
  const item = props.items[index];
  const current = item.id === props.currentId;
  const shown = !props.hidden.has(index);

  switch (item.kind) {
    case "space": {
      const mentions = item.attention !== null && item.attention > 0 ? item.attention : null;
      const unread = mentions === null && item.unread !== null && item.unread > 0;
      const button = (
        <button
          type="button"
          data-scope="switcher"
          data-part="item"
          {...bindings}
          ref={(node) => {
            bindings.ref(node);
            if (node !== null) setAnchor(node);
          }}
        >
          <span data-scope="switcher" data-part="thumb-frame" aria-hidden="true">
            <LensGlass item={item} size={current ? CURRENT_LENS_PX : LENS_PX} />
            {item.refreshing && <SyncRing turning={shown} />}
            {!current && mentions !== null && (
              <span data-scope="switcher" data-part="badge" data-kind="count" data-type="badge">
                {formatCount(mentions)}
              </span>
            )}
            {!current && unread && <span data-scope="switcher" data-part="badge" data-kind="dot" />}
            {!current && item.voiceLive === true && <span data-scope="switcher" data-part="voice" />}
          </span>
        </button>
      );
      return (
        <HubHoverCard label={item.name} size="sm" content={<Peek item={item} anchor={anchor} />}>
          {button}
        </HubHoverCard>
      );
    }
    case "group":
      return (
        <HubTooltip content={<span lang={userTextLang(item.label)}>{item.label}</span>}>
          <button type="button" data-scope="switcher" data-part="item" {...bindings}>
            <span data-scope="switcher" data-part="thumb-frame" aria-hidden="true">
              <span data-scope="switcher" data-part="glass" data-glyph="">
                <Folder size={15} />
              </span>
              {item.unread !== null && item.unread > 0 && (
                <span data-scope="switcher" data-part="badge" data-kind="dot" />
              )}
              {item.refreshing && <SyncRing turning={shown} />}
            </span>
          </button>
        </HubTooltip>
      );
    case "create":
    case "join":
      return (
        <HubTooltip content={bindings["aria-label"]}>
          <button type="button" data-scope="switcher" data-part="item" data-action="" {...bindings}>
            <span data-scope="switcher" data-part="thumb-frame" aria-hidden="true">
              {item.kind === "create" ? <Plus size={15} /> : <Link2 size={15} />}
            </span>
          </button>
        </HubTooltip>
      );
  }
}

function MoreEntry({ props }: { props: SpaceSwitcherProps }) {
  const bindings = props.moreProps();
  const count = props.hidden.size;
  const attention = [...props.hidden].some((index) => {
    const item = props.items[index];
    return (item?.kind === "space" || item?.kind === "group") && (item.unread ?? 0) > 0;
  });
  return (
    <HubTooltip content={bindings["aria-label"]}>
      <button type="button" data-scope="switcher" data-part="item" data-action="" {...bindings}>
        <span data-scope="switcher" data-part="thumb-frame" aria-hidden="true">
          <span data-scope="switcher" data-part="code" data-type="badge">
            +{formatCount(count)}
          </span>
          {attention && <span data-scope="switcher" data-part="badge" data-kind="dot" />}
        </span>
      </button>
    </HubTooltip>
  );
}

/** A glide from `dx` px back to the element's place, on the pack's spring. */
function glide(element: HTMLElement, dx: number): void {
  element.animate([{ transform: `translateX(${dx}px)` }, { transform: "translateX(0)" }], {
    duration: LENS_SPRING_MS,
    easing: LENS_SPRING,
  });
}

export function SpaceSwitcher(props: SpaceSwitcherProps) {
  const { messages } = useI18n();
  const list = useRef<HTMLUListElement>(null);
  const { items, currentId, orientation, status, hidden, onOverflow } = props;
  const currentIndex = currentId === null ? -1 : items.findIndex((item) => item.id === currentId);

  const layout = useRef({ currentIndex, onOverflow });
  useLayoutEffect(() => {
    layout.current = { currentIndex, onOverflow };
  });

  // A change of Space grows the new lens and shrinks the old one: the new one scales from its old
  // size, and the lenses between them glide to their new places. Offsets come from indices (the
  // current lens is 8 px wider), never from reading layout.
  const reduced = useStore(appliedAppearanceStore, (state) => state.effective.motion === "reduced");
  const shownCurrent = useRef(currentIndex);
  useLayoutEffect(() => {
    const previous = shownCurrent.current;
    shownCurrent.current = currentIndex;
    const element = list.current;
    // Under a portal the row is covered: it takes its new state at once.
    if (element === null || previous === currentIndex || reduced || portalStore.getState().phase !== "idle") return;
    for (const entry of element.querySelectorAll<HTMLElement>(':scope > [data-part="entry"]:not([data-overflow])')) {
      const index = entry.dataset.kind === "more" ? Infinity : Number(entry.dataset.index);
      if (Number.isNaN(index)) continue;
      const shrank = previous >= 0 && index > previous ? -CURRENT_GROWTH : 0;
      const grew = currentIndex >= 0 && index > currentIndex ? CURRENT_GROWTH : 0;
      const shift = shrank + grew;
      if (shift !== 0) glide(entry, -shift);
      if (index === currentIndex) {
        const lens = entry.querySelector<HTMLElement>('[data-part="item"]');
        lens?.animate([{ transform: `scale(${LENS_PX / CURRENT_LENS_PX})` }, { transform: "scale(1)" }], {
          duration: LENS_SPRING_MS,
          easing: LENS_SPRING,
        });
      }
    }
  }, [currentIndex, reduced]);

  useLayoutEffect(() => {
    const element = list.current;
    if (element === null) return undefined;
    const measure = () => {
      const { currentIndex: current, onOverflow: report } = layout.current;
      const entries = [...element.querySelectorAll<HTMLElement>(':scope > [data-part="entry"][data-index]')];
      const fixed = [
        ...element.querySelectorAll<HTMLElement>(':scope > [data-part="entry"]:is([data-kind="skeleton"], [data-kind="error"])'),
      ];
      const style = getComputedStyle(element);
      const gap = Number.parseFloat(style.columnGap) || 0;
      const room = element.clientWidth - Number.parseFloat(style.paddingLeft) - Number.parseFloat(style.paddingRight);
      const taken = fixed.reduce((sum, entry) => sum + entry.offsetWidth + gap, 0);
      const more = element.querySelector<HTMLElement>(':scope > [data-part="entry"][data-kind="more"]');
      const sizes = entries.map((entry) => entry.offsetWidth);
      report(overflowingItems(sizes, gap, room - taken, (more?.offsetWidth ?? 0) + gap, current));
    };
    // The observer's first report (after layout, before paint) measures; nothing reads layout
    // inside the commit.
    const observer = new ResizeObserver(measure);
    observer.observe(element);
    for (const entry of element.children) observer.observe(entry);
    return () => observer.disconnect();
  }, [items, currentIndex, status]);

  return (
    <ul ref={list} data-scope="switcher" data-part="list" data-orientation={orientation} data-status={status}>
      {status === "loading" &&
        Array.from({ length: SKELETON_ITEMS }, (_, index) => (
          <li key={`skeleton-${index}`} data-scope="switcher" data-part="entry" data-kind="skeleton" aria-hidden="true">
            <HubSkeleton shape="circle" width="short" />
          </li>
        ))}
      {status === "error" && (
        <li data-scope="switcher" data-part="entry" data-kind="error" role="alert">
          <span data-scope="switcher" data-part="error" data-type="caption">
            {messages.shell.switcher.error}
          </span>
          <HubButton size="xs" variant="ghost" icon={<RotateCcw size={14} aria-hidden="true" />} onClick={props.onRetry}>
            {messages.shell.switcher.retry}
          </HubButton>
        </li>
      )}
      {items.map((item, index) => (
        <li
          key={item.id}
          data-scope="switcher"
          data-part="entry"
          data-kind={item.kind}
          data-index={index}
          data-current={item.id === currentId ? "" : undefined}
          data-overflow={hidden.has(index) ? "" : undefined}
          inert={hidden.has(index) || undefined}
        >
          <SwitcherEntry props={props} index={index} />
        </li>
      ))}
      <li
        data-scope="switcher"
        data-part="entry"
        data-kind="more"
        data-overflow={hidden.size === 0 ? "" : undefined}
        inert={hidden.size === 0 || undefined}
      >
        <MoreEntry props={props} />
      </li>
    </ul>
  );
}
