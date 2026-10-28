import { anatomyProps } from "../../../ui/anatomy";
// Aperture's lens row (design-system 4.3 "Lens row", 9.5; the mockup's
// `.lensrow`, `.lens`): every Space is a camera lens onto its own place, in
// a row across the title band's centre. A lens is a 2 px brushed metal ring
// around graphite glass; its picture is the place at the mockup's lens
// framing, softened and desaturated until the lens is hovered or current,
// when the sharp picture fades in (opacity) and, on hover, scales 1.12. The
// current lens is 50 px (the others 42) with the red index dot under it;
// a change of Space grows the new lens from its old size and lets the
// lenses it moves glide to their places on the spring (FLIP, from indices,
// no layout read). Mentions carry a red count, unread messages an ink dot,
// live voice a green dot; a refreshing Space's lens has a dashed ring
// turning around it (static under reduced motion). Groups are lenses with a
// folder glyph; `+` creates and the link joins.
//
// Behaviour is the host's: every item spreads `useSwitcherItem` on its one
// focusable element (roving focus, keys, activation, prepare on hover, the
// context menu). More lenses than the row holds scroll (owner 2026-09-29,
// useSwitcherScroller): the wheel scrolls the row sideways, its edges fade
// where there is more, the current lens scrolls into view, and `+` and the
// link stay pinned after the row.

import { Link2, Plus, RotateCcw } from "lucide-react";
import { useLayoutEffect, useMemo, useRef, useState } from "react";
import { useStore } from "zustand";

import { useSwitcherItem } from "../../../../app/shell/useSwitcherItem";
import { switcherSections, useShownInSwitcher, useSwitcherScroller } from "../../../../app/shell/useSwitcherScroller";
import { SpaceImageLayer } from "../../../../features/scopedSpaces/SpaceImageLayer";
import { useI18n } from "../../../../i18n/I18nProvider";
import { FolderArtGlyph, folderTintStyle } from "../../../../features/dock/FolderArt";
import { appliedAppearanceStore } from "../../../theme/applyAppearance";
import { useDecor, type SpaceSwitcherProps } from "../../../theme/decorSlots";
import { HubHoverCard } from "../../../ui/overlay/HubHoverCard";
import { portalStore } from "../../../ui/portal/portalStore";
import { HubButton } from "../../../ui/primitive/HubButton";
import { HubSkeleton } from "../../../ui/primitive/HubSkeleton";
import { HubTooltip } from "../../../ui/primitive/HubTooltip";
import { CATALOG_FRAMINGS } from "../art/scenes";
import { LENS_SPRING, LENS_SPRING_MS, SYNC_TURN_MS } from "../portal/curves";
import { Aperture } from "./aperture";

const SKELETON_ITEMS = 4;
/** The lenses' boxes (`.lens`: 42 px, the current one 50) and their 2 px metal ring. */
export const LENS_PX = 42;
export const CURRENT_LENS_PX = 50;
export const RING_PX = 2;
/** How much wider the current lens's box is than the others'. */
const CURRENT_GROWTH = CURRENT_LENS_PX - LENS_PX;

function formatCount(value: number): string {
  return value > 99 ? "99+" : String(value);
}

/** The glass of a Space's lens: its place at the lens framing, soft under sharp. */
function LensGlass({ item, size }: { item: Extract<SpaceSwitcherProps["items"][number], { kind: "space" }>; size: number }) {
  const glass = size - 2 * RING_PX;
  return (
    <span data-scope="switcher" data-part="glass" className="hub-has-scope hub-scope-switcher hub-has-part hub-part-glass">
      {item.syncing === null && (
        <Aperture place={item.place} w={glass} h={glass} width={CATALOG_FRAMINGS.lens.k * glass} f={CATALOG_FRAMINGS.lens.f} soft part="lens" />
      )}
      <SpaceImageLayer spaceId={item.spaceId} />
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
    <svg ref={ring} data-scope="switcher" data-part="sync-ring" viewBox="0 0 50 50" focusable="false" aria-hidden="true" className="hub-has-scope hub-scope-switcher hub-has-part hub-part-sync-ring">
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
  // Only a lens the row shows turns its loops (a scrolled-away one stands still).
  const shown = useShownInSwitcher(anchor);

  switch (item.kind) {
    case "space": {
      const mentions = item.attention !== null && item.attention > 0 ? item.attention : null;
      const unread = mentions === null && item.unread !== null && item.unread > 0;
      const button = (
        <button
          type="button"
          {...anatomyProps("button", {
"data-scope": "switcher",
"data-part": "item",
...(bindings)
})}
          ref={(node) => {
            bindings.ref(node);
            if (node !== null) setAnchor(node);
          }}
        >
          <span data-scope="switcher" data-part="thumb-frame" aria-hidden="true" className="hub-has-scope hub-scope-switcher hub-has-part hub-part-thumb-frame">
            <LensGlass item={item} size={current ? CURRENT_LENS_PX : LENS_PX} />
            {item.refreshing && <SyncRing turning={shown} />}
          </span>
          {!current && mentions !== null && (
            <span data-scope="switcher" data-part="badge"
              aria-hidden="true" data-kind="count" data-type="badge"
              className="hub-has-scope hub-scope-switcher hub-has-part hub-part-badge">
              {formatCount(mentions)}
            </span>
          )}
            {!current && unread && <span data-scope="switcher" data-part="badge"
              aria-hidden="true" data-kind="dot"
              className="hub-has-scope hub-scope-switcher hub-has-part hub-part-badge" />}
            {!current && item.voiceLive === true && <span data-scope="switcher" data-part="voice"
              className="hub-has-scope hub-scope-switcher hub-has-part hub-part-voice" />}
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
        <HubTooltip content={<span data-user-text="">{item.label}</span>}>
          <button type="button" {...anatomyProps("button", {
"data-scope": "switcher",
"data-part": "item",
"data-folder": "",
"style": folderTintStyle(item.folderId),
...(bindings)
})}>
            <span data-scope="switcher" data-part="thumb-frame" aria-hidden="true" className="hub-has-scope hub-scope-switcher hub-has-part hub-part-thumb-frame">
              <span data-scope="switcher" data-part="glass" data-glyph="" className="hub-has-scope hub-scope-switcher hub-has-part hub-part-glass">
                <FolderArtGlyph accountId={props.accountId} folderId={item.folderId} size={15} spaces={item.children} />
              </span>
              {item.refreshing && <SyncRing turning={shown} />}
            </span>
            {item.unread !== null && item.unread > 0 && (
              <span data-scope="switcher" data-part="badge"
                aria-hidden="true" data-kind="dot"
                className="hub-has-scope hub-scope-switcher hub-has-part hub-part-badge" />
            )}
          </button>
        </HubTooltip>
      );
    case "create":
    case "join":
      return (
        <HubTooltip content={bindings["aria-label"]}>
          <button type="button" {...anatomyProps("button", {
"data-scope": "switcher",
"data-part": "item",
"data-action": "",
...(bindings)
})}>
            <span data-scope="switcher" data-part="thumb-frame" aria-hidden="true" className="hub-has-scope hub-scope-switcher hub-has-part hub-part-thumb-frame">
              {item.kind === "create" ? <Plus size={15} /> : <Link2 size={15} />}
            </span>
            {!props.items.some(item => item.kind === "space" || item.kind === "group") && <span data-dock-action-name="" aria-hidden="true">{bindings["aria-label"]}</span>}
          </button>
        </HubTooltip>
      );
  }
}

function glide(element: HTMLElement, dx: number, axis: "X" | "Y" = "X"): void {
  element.animate([{ transform: `translate${axis}(${dx}px)` }, { transform: `translate${axis}(0)` }], {
    duration: LENS_SPRING_MS,
    easing: LENS_SPRING,
  });
}

/** One lens and the row's gap (styles/skins/shell-lens.css): how far a folder's opening moves the rest. */
const FOLDER_STEP = LENS_PX + 8;
/** The lenses of an opening folder arrive one after another, this far apart. */
const FOLDER_STAGGER_MS = 28;

/** The Spaces shown out of folders, by item id, with the folder each sits in. */
function openFolderSpaces(items: SpaceSwitcherProps["items"]): ReadonlyMap<string, string> {
  const open = new Map<string, string>();
  for (const item of items) if (item.kind === "space" && item.folderId !== null) open.set(item.id, item.folderId);
  return open;
}

export function SpaceSwitcher(props: SpaceSwitcherProps) {
  const { messages } = useI18n();
  const list = useRef<HTMLUListElement>(null);
  const actionList = useRef<HTMLUListElement>(null);
  const { items, currentId, orientation, status } = props;
  const currentIndex = currentId === null ? -1 : items.findIndex((item) => item.id === currentId);
  const { places, actions } = switcherSections(items);
  const contentKey = useMemo(() => ({ items, status }), [items, status]);
  useSwitcherScroller(list, { orientation, currentId, contentKey });

  // A change of Space grows the new lens and shrinks the old one: the new one scales from its old
  // size, and the lenses between them glide to their new places. Offsets come from indices (the
  // current lens is 8 px wider), never from reading layout. The pinned lenses after the row move
  // only while the row is not scrolling (it grows with its lenses).
  const reduced = useStore(appliedAppearanceStore, (state) => state.effective.motion === "reduced");
  const shownCurrent = useRef(currentIndex);
  useLayoutEffect(() => {
    const previous = shownCurrent.current;
    shownCurrent.current = currentIndex;
    const element = list.current;
    // Under a portal the row is covered: it takes its new state at once.
    if (element === null || previous === currentIndex || reduced || portalStore.getState().phase !== "idle") return;
    const scrolling = element.hasAttribute("data-scroll-before") || element.hasAttribute("data-scroll-after");
    const entries = [
      ...element.querySelectorAll<HTMLElement>(':scope > [data-part="entry"][data-index]'),
      ...(scrolling ? [] : (actionList.current?.querySelectorAll<HTMLElement>(':scope > [data-part="entry"][data-index]') ?? [])),
    ];
    for (const entry of entries) {
      const index = Number(entry.dataset.index);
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

  // A folder that opens grows its lenses in place (scale and opacity, one after another) while
  // the lenses after it glide aside; one that closes lets the lenses after it glide back. Only
  // transform and opacity move, the offsets come from indices, and nothing moves under reduced
  // motion or a portal.
  const shownFolderSpaces = useRef(openFolderSpaces(items));
  useLayoutEffect(() => {
    const before = shownFolderSpaces.current;
    const now = openFolderSpaces(items);
    shownFolderSpaces.current = now;
    const element = list.current;
    if (element === null || reduced || portalStore.getState().phase !== "idle") return;
    const axis = orientation === "vertical" ? "Y" : "X";
    const entries = [...element.querySelectorAll<HTMLElement>(':scope > [data-part="entry"][data-index]')];
    const indexOf = (entryElement: HTMLElement) => Number(entryElement.dataset.index);
    const opened = items.flatMap((item, index) => (now.has(item.id) && !before.has(item.id) ? [index] : []));
    if (opened.length > 0) {
      const first = opened[0];
      for (const entryElement of entries) {
        const index = indexOf(entryElement);
        const order = opened.indexOf(index);
        if (order >= 0) {
          entryElement.animate([{ opacity: 0, transform: "scale(0.6)" }, { opacity: 1, transform: "none" }], {
            duration: LENS_SPRING_MS,
            delay: order * FOLDER_STAGGER_MS,
            easing: LENS_SPRING,
            fill: "backwards",
          });
        } else if (index > first) {
          glide(entryElement, -opened.filter((openedIndex) => openedIndex < index).length * FOLDER_STEP, axis);
        }
      }
    }
    const closedFolders = new Map<string, number>();
    for (const [id, folderId] of before) {
      if (!now.has(id)) closedFolders.set(folderId, (closedFolders.get(folderId) ?? 0) + 1);
    }
    for (const [folderId, count] of closedFolders) {
      const groupIndex = items.findIndex((item) => item.kind === "group" && item.folderId === folderId);
      if (groupIndex < 0) continue;
      for (const entryElement of entries) {
        if (indexOf(entryElement) > groupIndex) glide(entryElement, count * FOLDER_STEP, axis);
      }
    }
  }, [items, orientation, reduced]);

  const entry = (index: number) => (
    <li
      key={items[index].id}
      data-scope="switcher"
      data-part="entry"
      data-kind={items[index].kind}
      data-index={index}
      data-current={items[index].id === currentId ? "" : undefined} className="hub-has-scope hub-scope-switcher hub-has-part hub-part-entry"
    >
      <SwitcherEntry props={props} index={index} />
    </li>
  );

  return (
    <>
      <ul
        ref={list}
        data-scope="switcher"
        data-part="list"
        data-orientation={orientation}
        data-status={status}
        data-scroller="" className="hub-has-scope hub-scope-switcher hub-has-part hub-part-list"
      >
        {status === "loading" &&
          Array.from({ length: SKELETON_ITEMS }, (_, index) => (
            <li key={`skeleton-${index}`} data-scope="switcher" data-part="entry" data-kind="skeleton" aria-hidden="true" className="hub-has-scope hub-scope-switcher hub-has-part hub-part-entry">
              <HubSkeleton shape="circle" width="short" />
            </li>
          ))}
        {status === "error" && (
          <li data-scope="switcher" data-part="entry" data-kind="error" role="alert" className="hub-has-scope hub-scope-switcher hub-has-part hub-part-entry">
            <span data-scope="switcher" data-part="error" data-type="caption" className="hub-has-scope hub-scope-switcher hub-has-part hub-part-error">
              {messages.scopedSpaces.errorMessage(props.errorCode ?? null)}
            </span>
            <HubButton size="xs" variant="ghost" icon={<RotateCcw size={14} aria-hidden="true" />} onClick={props.onRetry}>
              {messages.shell.switcher.retry}
            </HubButton>
          </li>
        )}
        {places.map(entry)}
      </ul>
      {actions.length > 0 && (
        <ul ref={actionList} data-scope="switcher" data-part="actions" data-orientation={orientation} className="hub-has-scope hub-scope-switcher hub-has-part hub-part-actions">
          {actions.map(entry)}
        </ul>
      )}
    </>
  );
}
