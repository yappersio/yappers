import { anatomyProps } from "../../../ui/anatomy";
// Pixel City's skyline (design-system 4.5 "Skyline", 9.5; the mockup's
// `.lm`): every Space is its landmark's sprite standing on the fisheye
// horizon, 96 px apart from x 316, with its name on a sign below (the
// current Space's sign is a cream plate). A Space with unread messages
// shows a square dot on its sign, one with mentions a vermilion count over
// its landmark, one this device is in voice with a stepped equaliser; one
// still syncing stands as a scaffold. A dithered column of light rises
// behind the current landmark in steps and sinks when a portal leaves it.
// A crane creates a Space and a door joins one. Lit windows and beacons
// blink in steps (ambient). Folders stand as a sign with their count. At
// idle it makes every Space's portal picture, so a travel's Prepare finds
// them.
//
// Behaviour is the host's: every item spreads `useSwitcherItem` on its one
// focusable element (roving focus, keys, activation, prepare on hover, the
// context menu). More landmarks than the bar holds scroll (owner 2026-09-29,
// useSwitcherScroller): the landmarks run along the static ground between
// the skyline's start and the crane, each re-standing on the fisheye horizon
// where it now is as it moves (a base per x, written straight to its entry),
// the ends fade in two pixel steps where the street goes on, the wheel
// scrolls it, and the current landmark scrolls into view. The crane and the
// door stay pinned after the street.

import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState, useSyncExternalStore, type CSSProperties, type RefObject } from "react";
import { useStore } from "zustand";

import type { SwitcherItem, SwitcherSpaceItem } from "../../../../app/shell/switcherModel";
import { useSwitcherItem } from "../../../../app/shell/useSwitcherItem";
import { switcherSections, useSwitcherScroller } from "../../../../app/shell/useSwitcherScroller";
import { useSpaceIconUrl } from "../../../../features/scopedSpaces/spaceImages";
import { useI18n } from "../../../../i18n/I18nProvider";
import { FolderArtGlyph, folderTintStyle } from "../../../../features/dock/FolderArt";
import { appliedAppearanceStore } from "../../../theme/applyAppearance";
import { useDecor, type SpaceSwitcherProps } from "../../../theme/decorSlots";
import { useAmbientLoop } from "../../../ui/motion/ambientPolicy";
import { HubHoverCard } from "../../../ui/overlay/HubHoverCard";
import { effects } from "../../../ui/portal/effectsClient";
import { portalStore } from "../../../ui/portal/portalStore";
import { windowSizeStore } from "../../../ui/portal/worldBakeQueue";
import { HubButton } from "../../../ui/primitive/HubButton";
import { HubSkeleton } from "../../../ui/primitive/HubSkeleton";
import { HubTooltip } from "../../../ui/primitive/HubTooltip";
import { CRANE, DOOR, SCAFFOLD, type LandmarkSprite } from "../art/sprites";
import {
  BLINK_KEYS,
  BLINK_MS,
  EQ_DELAYS,
  EQ_KEYS,
  EQ_MS,
  RISE_MS,
  RISE_STEPS,
  SHIMMER_DELAYS,
  SHIMMER_MS,
  SINK_MS,
  SINK_STEPS,
  TWINKLE_MS,
} from "../portal/curves";
import { BarBuildingsContext, useBarBuildings, useSpaceBuildingSprite } from "./barBuildings";
import { PixelSprite } from "./PixelSprite";
import { LANDMARK_FIRST_X, horizonY } from "./skyline";

const SKELETON_ITEMS = 4;
/** A Space's (and a folder's) box, and an action's (the mockup's `.lm` widths). */
const SPACE_W = 92;
const ACTION_W = SPACE_W;
/** The gaps before the crane and before the door (the mockup's `x + 2` after `x += 96` and `x += 70`). */
const CREATE_LEAD = 4;
const JOIN_LEAD = 4;
/** The room kept between the skyline and the search plate. */
const TRAIL_ROOM = 16;

function formatCount(value: number): string {
  return value > 99 ? "99+" : String(value);
}

/** Natural sign widths determine each lot's width; names keep their room on the street. */
function useSignWidths(list: RefObject<HTMLUListElement | null>, content: unknown) {
  const [widths, setWidths] = useState<Record<string, number>>({});
  useLayoutEffect(() => {
    const element = list.current;
    if (!element) return;
    let live = true;
    let frame = 0;
    const mutations = new MutationObserver(() => {
      cancelAnimationFrame(frame);
      frame = requestAnimationFrame(measure);
    });
    const observe = () => mutations.observe(element, { childList: true, subtree: true });
    const measure = () => {
      if (!live) return;
      mutations.disconnect();
      const next: Record<string, number> = {};
      const scale = element.getBoundingClientRect().width / element.offsetWidth || 1;
      for (const entry of element.querySelectorAll<HTMLElement>("[data-index]")) {
        const sign = entry.querySelector<HTMLElement>('[data-part="label"]');
        if (!sign) continue;
        const probe = sign.cloneNode(true) as HTMLElement;
        probe.style.cssText = "position:absolute;visibility:hidden;display:flex;" +
          "inline-size:max-content;max-inline-size:none";
        probe.querySelectorAll<HTMLElement>('[data-part="name"]').forEach(name => {
          name.style.cssText = "display:block;max-inline-size:none;inline-size:max-content;flex:none";
        });
        sign.parentElement!.append(probe);
        next[entry.dataset.index!] = Math.max(
          SPACE_W, Math.ceil(probe.getBoundingClientRect().width / scale) + 2,
        );
        probe.remove();
      }
      observe();
      setWidths(previous => JSON.stringify(previous) === JSON.stringify(next) ? previous : next);
    };
    observe();
    void document.fonts.ready.then(measure);
    document.fonts.addEventListener("loadingdone", measure);
    return () => {
      live = false;
      cancelAnimationFrame(frame);
      mutations.disconnect();
      document.fonts.removeEventListener("loadingdone", measure);
    };
  }, [list, content]);
  return widths;
}

/** The pinned actions' centres from the street's end: the crane after a lead, the door right after it. */
function actionCentres(items: readonly SwitcherItem[]): { xs: number[]; width: number } {
  const xs: number[] = [];
  let edge = 0;
  let previous: SwitcherItem | null = null;
  for (const item of items) {
    edge += item.kind === "join" && previous?.kind === "create" ? JOIN_LEAD : CREATE_LEAD;
    xs.push(edge + ACTION_W / 2);
    edge += ACTION_W;
    previous = item;
  }
  return { xs, width: edge };
}

// ---------------------------------------------------------------------------
// The lit cells' stepped blink and the equaliser (ambient).

function useLitCells(ref: RefObject<Element | null>) {
  useAmbientLoop("beacon", ref, (element, mode) => {
    const slow = mode === "slow";
    const loops: Animation[] = [];
    for (const group of element.querySelectorAll('[data-lit="blink"]')) {
      loops.push(group.animate(BLINK_KEYS, { duration: slow ? 10_000 : BLINK_MS, iterations: Infinity }));
    }
    if (!slow) {
      for (const group of element.querySelectorAll('[data-lit="twinkle"]')) {
        loops.push(group.animate(BLINK_KEYS, { duration: TWINKLE_MS, iterations: Infinity }));
      }
    }
    return loops;
  });
}

/** A landmark sprite whose lit cells blink (a loop only where it has lit cells). */
function LandmarkArt({ sprite, still = false }: { sprite: LandmarkSprite; still?: boolean }) {
  const ref = useRef<HTMLSpanElement>(null);
  useLitCells(ref);
  return (
    <span ref={still ? undefined : ref} data-scope="switcher" data-part="thumb" className="hub-has-scope hub-scope-switcher hub-has-part hub-part-thumb">
      <PixelSprite sprite={sprite} />
    </span>
  );
}

/**
 * A Space's uploaded icon (test round 1, T9) as a small square on its sign. Pixel City draws a
 * Space as a landmark on the skyline, and the landmark stays; the icon rides on the sign under it.
 */
function IconChip({ spaceId }: { spaceId: string }) {
  const url = useSpaceIconUrl(spaceId);
  if (url === null) return null;
  return <img data-scope="switcher" data-part="icon" src={url} alt="" draggable={false} className="hub-has-scope hub-scope-switcher hub-has-part hub-part-icon" />;
}

function LiveBars() {
  const ref = useRef<HTMLSpanElement>(null);
  useAmbientLoop("decor", ref, (element) =>
    [...element.children].map((bar, index) =>
      bar.animate(EQ_KEYS, {
        duration: EQ_MS,
        delay: EQ_DELAYS[index] ?? 0,
        iterations: Infinity,
        easing: "steps(3, jump-none)",
      }),
    ),
  );
  return (
    <span ref={ref} data-scope="switcher" data-part="voice" aria-hidden="true" className="hub-has-scope hub-scope-switcher hub-has-part hub-part-voice">
      <i />
      <i />
      <i />
    </span>
  );
}

// ---------------------------------------------------------------------------
// The "you are here" light column.

function Beacon({ rise }: { rise: boolean }) {
  const frame = useRef<HTMLSpanElement>(null);
  const column = useRef<HTMLSpanElement>(null);
  const bands = useRef<HTMLSpanElement>(null);
  const reduced = useStore(appliedAppearanceStore, (state) => state.effective.motion === "reduced");
  useAmbientLoop("beacon", bands, (element, mode) =>
    mode === "slow"
      ? []
      : [...element.children].map((band, at) =>
          band.animate(
            // The bands start one unit early (the skin), so a unit's shift is the mockup's rest pose.
            [
              { offset: 0, transform: "translateX(var(--hub-px))", easing: "steps(1, jump-end)" },
              { offset: 0.5, transform: "translateX(0px)", easing: "steps(1, jump-end)" },
              { offset: 1, transform: "translateX(0px)" },
            ],
            { duration: SHIMMER_MS, delay: SHIMMER_DELAYS[at] ?? 0, iterations: Infinity },
          ),
        ),
  );
  /** Slides the window over the still column: up from below (rise) or down out of sight (sink). */
  const slide = (up: boolean, duration: number, steps: number) => {
    if (frame.current === null || column.current === null) return;
    const timing = { duration, easing: `steps(${steps}, jump-end)`, fill: up ? ("backwards" as const) : ("forwards" as const) };
    const [from, to] = up ? ["100%", "0%"] : ["0%", "100%"];
    frame.current.animate([{ transform: `translateY(${from})` }, { transform: `translateY(${to})` }], timing);
    column.current.animate([{ transform: `translateY(-${from})` }, { transform: `translateY(-${to})` }], timing);
  };
  // It rises where it arrives (not at the first paint) and sinks when a Space portal leaves it.
  const rises = useRef(rise);
  useLayoutEffect(() => {
    if (rises.current && !reduced) slide(true, RISE_MS, RISE_STEPS);
  }, [reduced]);
  useEffect(() => {
    if (reduced) return undefined;
    return portalStore.subscribe((state, previous) => {
      if (state.phase !== "cover" || previous.phase === "cover") return;
      if (state.kind === "space" || state.kind === "space-quick") slide(false, SINK_MS, SINK_STEPS);
    });
  }, [reduced]);
  return (
    <span
      ref={frame}
      data-scope="switcher"
      data-part="beacon"
      aria-hidden="true" className="hub-has-scope hub-scope-switcher hub-has-part hub-part-beacon"
    >
      <span ref={column} data-scope="switcher" data-part="beacon-column" className="hub-has-scope hub-scope-switcher hub-has-part hub-part-beacon-column">
        <span ref={bands} data-scope="switcher" data-part="beacon-bands" className="hub-has-scope hub-scope-switcher hub-has-part hub-part-beacon-bands">
          <i data-band="3" />
          <i data-band="2" />
          <i data-band="1" />
        </span>
      </span>
    </span>
  );
}

// ---------------------------------------------------------------------------
// Items.

/** A Space's building on the bar (`barBuildings.ts`). */
export function SpaceLandmark({ item, still = false }: { item: SwitcherSpaceItem; still?: boolean }) {
  return <LandmarkArt sprite={useSpaceBuildingSprite(item)} still={still} />;
}

function SwitcherEntry({ props, index }: { props: SpaceSwitcherProps; index: number }) {
  const { messages } = useI18n();
  const text = messages.experiencePixel.skyline;
  const bindings = useSwitcherItem(props, index);
  const [anchor, setAnchor] = useState<HTMLButtonElement | null>(null);
  const Peek = useDecor("SpacePeek");
  const item = props.items[index];
  const current = item.id === props.currentId;

  switch (item.kind) {
    case "space": {
      const mentions = item.attention !== null && item.attention > 0 ? item.attention : null;
      const unread = !current && mentions === null && item.unread !== null && item.unread > 0;
      const button = (
        <button
          type="button"
          {...anatomyProps("button", {
"data-scope": "switcher",
"data-part": "item",
"data-syncing": item.syncing === null ? undefined : "",
"data-refreshing": item.refreshing ? "" : undefined,
...(bindings)
})}
          ref={(node) => {
            bindings.ref(node);
            if (node !== null) setAnchor(node);
          }}
        >
          <span data-scope="switcher" data-part="thumb-frame" aria-hidden="true" className="hub-has-scope hub-scope-switcher hub-has-part hub-part-thumb-frame">
            <SpaceLandmark item={item} />

            {item.voiceLive === true && <LiveBars />}
          </span>
          <span data-scope="switcher" data-part="label" aria-hidden="true" data-user-text="" className="hub-has-scope hub-scope-switcher hub-has-part hub-part-label">
            {unread && <i data-scope="switcher" data-part="dot" className="hub-has-scope hub-scope-switcher hub-has-part hub-part-dot" />}
            <IconChip spaceId={item.spaceId} />
            <span data-scope="switcher" data-part="name" className="hub-has-scope hub-scope-switcher hub-has-part hub-part-name">
              {item.name}
            </span>
          </span>
          {!current && mentions !== null && (
            <span data-scope="switcher" data-part="badge"
              aria-hidden="true" data-kind="count" data-type="badge"
              className="hub-has-scope hub-scope-switcher hub-has-part hub-part-badge">
              {formatCount(mentions)}
            </span>
          )}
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
              <span data-scope="switcher" data-part="thumb" data-glyph="" className="hub-has-scope hub-scope-switcher hub-has-part hub-part-thumb">
                <FolderArtGlyph accountId={props.accountId} folderId={item.folderId} size={18} spaces={item.children} />
              </span>
            </span>
            <span data-scope="switcher" data-part="label" aria-hidden="true" data-user-text="" className="hub-has-scope hub-scope-switcher hub-has-part hub-part-label">
              <span data-scope="switcher" data-part="name" className="hub-has-scope hub-scope-switcher hub-has-part hub-part-name">
                {item.label}
              </span>
            {item.unread !== null && item.unread > 0 && (
              <b data-scope="switcher" data-part="count" data-numeric=""
                className="hub-has-scope hub-scope-switcher hub-has-part hub-part-count">
                {formatCount(item.unread)}
              </b>
            )}
            </span>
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
...(bindings)
})}>
            <span data-scope="switcher" data-part="thumb-frame" aria-hidden="true" className="hub-has-scope hub-scope-switcher hub-has-part hub-part-thumb-frame">
              <LandmarkArt sprite={item.kind === "create" ? CRANE : DOOR} />
            </span>
            {item.kind === "create" && <svg data-dock-plus="" aria-hidden="true" viewBox="0 0 20 20" width="20" height="20"><path d="M10 3v14M3 10h14" fill="none" stroke="currentColor" strokeWidth="2" /></svg>}
            <span data-scope="switcher" data-part="label" aria-hidden="true" className="hub-has-scope hub-scope-switcher hub-has-part hub-part-label">
              <span data-scope="switcher" data-part="name" className="hub-has-scope hub-scope-switcher hub-has-part hub-part-name">
                {item.kind === "create" ? text.create : text.join}
              </span>
            </span>
          </button>
        </HubTooltip>
      );
  }
}

/** The room from the skyline's start to the search plate, less the kept gap. */
function availableWidth(list: HTMLElement): number {
  const bar = list.closest<HTMLElement>('[data-scope="shell"][data-part="titlebar"]');
  const search = bar?.querySelector<HTMLElement>('[data-shell-part="search"]') ?? null;
  const start = list.getBoundingClientRect().left;
  const dock = list.closest<HTMLElement>('[data-region="switcher"]');
  const end = Math.min(search?.getBoundingClientRect().left ?? Infinity,
    dock?.getBoundingClientRect().right ?? bar?.getBoundingClientRect().right ?? start);
  const scale = bar ? bar.getBoundingClientRect().width / bar.clientWidth : 1;
  return (end - start) / scale - TRAIL_ROOM;
}

const NO_WINDOW = { width: 1440, height: 900 };

export function SpaceSwitcher(props: SpaceSwitcherProps) {
  const { messages } = useI18n();
  const list = useRef<HTMLUListElement>(null);
  const { items, currentId, orientation, status } = props;
  const size = useSyncExternalStore(windowSizeStore.subscribe, windowSizeStore.getSnapshot, () => NO_WINDOW);
  useEffect(() => {
    void effects.supported();
  }, []);

  // The light column rises whenever it moves, never at the first paint.
  const settled = useRef(false);
  useEffect(() => {
    settled.current = true;
  }, []);

  const { places: street, actions } = switcherSections(items);
  const signWidths = useSignWidths(list, items);
  const widths = street.map(index => signWidths[index] ?? SPACE_W);
  let edge = 0;
  const xs = widths.map(width => {
    const centre = edge + width / 2;
    edge += width + CREATE_LEAD;
    return centre;
  });
  const pinned = actionCentres(actions.map((index) => items[index]));
  const content = Math.max(0, edge - CREATE_LEAD);

  // The street's room: from its start to the search plate, less the kept gap and the pinned
  // crane and door (observed, never in a commit).
  const [room, setRoom] = useState(Number.POSITIVE_INFINITY);
  useLayoutEffect(() => {
    const element = list.current;
    if (element === null) return undefined;
    const bar = element.closest('[data-scope="shell"][data-part="titlebar"]');
    const measure = () => setRoom(availableWidth(element));
    const observer = new ResizeObserver(measure);
    observer.observe(element);
    const dock = element.closest('[data-region="switcher"]');
    if (dock) observer.observe(dock);
    if (bar !== null) observer.observe(bar);
    return () => observer.disconnect();
  }, []);
  // A street a few pixels too long takes them from the gap kept before the search plate rather
  // than scrolling by a hair.
  const fits = content <= room - pinned.width + TRAIL_ROOM;
  const width = fits ? content : Math.max(Math.min(content, room - pinned.width), Math.min(content, SPACE_W));

  // The street starts where the skyline's first landmark stood; a landmark's base is the
  // horizon under its centre on screen, so it keeps standing on the ground as the street moves.
  const start = LANDMARK_FIRST_X - SPACE_W / 2;
  const baseOf = useCallback(
    (x: number) => (Number.isNaN(x) ? 0 : size.width > 0 ? horizonY(x, size.width) : 60),
    [size.width],
  );
  const restand = useCallback(
    (scroller: HTMLElement) => {
      const left = scroller.scrollLeft;
      for (const entry of scroller.querySelectorAll<HTMLElement>(':scope > [data-part="entry"][data-centre]')) {
        const centre = Number(entry.dataset.centre);
        entry.style.setProperty("--_horizon", `${baseOf(start + centre - left)}px`);
      }
    },
    [baseOf, start],
  );
  const contentKey = useMemo(() => ({ items, status, width }), [items, status, width]);
  useSwitcherScroller(list, { orientation, currentId, contentKey, onScroll: restand });
  const buildings = useBarBuildings(props.accountId, items.filter((item): item is SwitcherSpaceItem => item.kind === "space"));

  return (
    <BarBuildingsContext.Provider value={buildings}>
      <ul
        ref={list}
        data-scope="switcher"
        data-part="list"
        data-orientation={orientation}
        data-status={status}
        data-scroller=""
        style={{ "--pixel-street-w": `${width}px` } as CSSProperties} className="hub-has-scope hub-scope-switcher hub-has-part hub-part-list"
      >
        {status === "loading" &&
          Array.from({ length: SKELETON_ITEMS }, (_, index) => (
            <li key={`skeleton-${index}`} data-scope="switcher" data-part="entry" data-kind="skeleton" aria-hidden="true" className="hub-has-scope hub-scope-switcher hub-has-part hub-part-entry">
              <HubSkeleton shape="rect" width="short" />
            </li>
          ))}
        {status === "error" && (
          <li data-scope="switcher" data-part="entry" data-kind="error" role="alert" className="hub-has-scope hub-scope-switcher hub-has-part hub-part-entry">
            <span data-scope="switcher" data-part="error" data-type="caption" className="hub-has-scope hub-scope-switcher hub-has-part hub-part-error">
              {messages.scopedSpaces.errorMessage(props.errorCode ?? null)}
            </span>
            <HubButton size="xs" variant="ghost" onClick={props.onRetry}>
              {messages.shell.switcher.retry}
            </HubButton>
          </li>
        )}
        {street.map((index, position) => {
          const item = items[index];
          const x = xs[position];
          const style = { "--_w": `${widths[position]}px`, "--_x": `${x}px`,
            "--_horizon": `${baseOf(start + x)}px` } as CSSProperties;
          return (
            <li
              key={item.id}
              data-scope="switcher"
              data-part="entry"
              data-kind={item.kind}
              data-index={index}
              data-centre={x}
              data-current={item.id === currentId ? "" : undefined}
              style={style} className="hub-has-scope hub-scope-switcher hub-has-part hub-part-entry"
            >
              {item.id === currentId && <Beacon rise={settled.current} />}
              <SwitcherEntry props={props} index={index} />
            </li>
          );
        })}
      </ul>
      {actions.length > 0 && (
        <ul
          data-scope="switcher"
          data-part="actions"
          data-orientation={orientation}
          style={{ "--pixel-street-w": `${width}px`, "--pixel-actions-w": `${pinned.width}px` } as CSSProperties} className="hub-has-scope hub-scope-switcher hub-has-part hub-part-actions"
        >
          {actions.map((index, position) => {
            const x = pinned.xs[position];
            const style = { "--_x": `${x}px`, "--_horizon": `${baseOf(start + width + x)}px` } as CSSProperties;
            return (
              <li key={items[index].id} data-scope="switcher" data-part="entry" data-kind={items[index].kind} data-index={index} style={style} className="hub-has-scope hub-scope-switcher hub-has-part hub-part-entry">
                <SwitcherEntry props={props} index={index} />
              </li>
            );
          })}
        </ul>
      )}
    </BarBuildingsContext.Provider>
  );
}
