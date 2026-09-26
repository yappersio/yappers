// Pixel City's skyline (design-system 4.5 "Skyline", 9.5; the mockup's
// `.lm`): every Space is its landmark's sprite standing on the fisheye
// horizon, 96 px apart from x 316, with its name on a sign below (the
// current Space's sign is a cream plate). A Space with unread messages
// shows a square dot on its sign, one with mentions a vermilion count over
// its landmark, one this device is in voice with a stepped equaliser; one
// still syncing stands as a scaffold. A dithered column of light rises
// behind the current landmark in steps and sinks when a portal leaves it.
// A crane creates a Space, a door joins one, and "+N" opens what does not
// fit. Lit windows and beacons blink in steps (ambient). Folders stand as
// a sign with their count. At idle it makes every Space's portal picture,
// so a travel's Prepare finds them.
//
// Behaviour is the host's: every item spreads `useSwitcherItem` on its one
// focusable element (roving focus, keys, activation, prepare on hover, the
// context menu). Only whole items show: the skyline measures what fits
// between its start and the search plate, keeps a prefix and the current
// Space, and reports the rest.

import { Folder } from "lucide-react";
import { useEffect, useLayoutEffect, useRef, useState, useSyncExternalStore, type CSSProperties, type RefObject } from "react";
import { useStore } from "zustand";

import { overflowingItems } from "../../../../app/shell/decor-defaults/SpaceSwitcher";
import type { SwitcherItem, SwitcherSpaceItem } from "../../../../app/shell/switcherModel";
import { useSwitcherItem } from "../../../../app/shell/useSwitcherItem";
import { useI18n } from "../../../../i18n/I18nProvider";
import { appliedAppearanceStore } from "../../../theme/applyAppearance";
import { useDecor, type SpaceSwitcherProps } from "../../../theme/decorSlots";
import { userTextLang } from "../../../theme/userTextLang";
import { derivePlace, placeKey } from "../../../ui/art/placeModel";
import { useAmbientLoop } from "../../../ui/motion/ambientPolicy";
import { HubHoverCard } from "../../../ui/overlay/HubHoverCard";
import { effects } from "../../../ui/portal/effectsClient";
import { portalStore } from "../../../ui/portal/portalStore";
import { windowSizeStore } from "../../../ui/portal/worldBakeQueue";
import { HubButton } from "../../../ui/primitive/HubButton";
import { HubSkeleton } from "../../../ui/primitive/HubSkeleton";
import { HubTooltip } from "../../../ui/primitive/HubTooltip";
import { CRANE, DOOR, SCAFFOLD, landmarkSprite, type LandmarkSprite } from "../art/sprites";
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
import { warmPictures } from "../portal/layers";
import { PixelSprite } from "./PixelSprite";
import { BAR_H, LANDMARK_FIRST_X, LANDMARK_PITCH, horizonY } from "./skyline";

const SKELETON_ITEMS = 4;
/** A Space's (and a folder's) box, and an action's (the mockup's `.lm` widths). */
const SPACE_W = 92;
const ACTION_W = 64;
/** The gaps before the crane and before the door (the mockup's `x + 2` after `x += 96` and `x += 70`). */
const CREATE_LEAD = 20;
const JOIN_LEAD = 6;
/** The room kept between the skyline and the search plate. */
const TRAIL_ROOM = 16;

function formatCount(value: number): string {
  return value > 99 ? "99+" : String(value);
}

/** An item's box width. */
function boxWidth(item: SwitcherItem): number {
  return item.kind === "space" || item.kind === "group" ? SPACE_W : ACTION_W;
}

/** Each item's centre x from the skyline's first centre, in order (hidden items take no room). */
function centres(items: readonly SwitcherItem[], hidden: ReadonlySet<number>, first: number): number[] {
  const out: number[] = [];
  let edge = first - SPACE_W / 2;
  let previous: SwitcherItem | null = null;
  items.forEach((item, index) => {
    if (hidden.has(index)) {
      out.push(Number.NaN);
      return;
    }
    const width = boxWidth(item);
    if (previous !== null) {
      const lead = item.kind === "create" ? CREATE_LEAD : item.kind === "join" && previous.kind === "create" ? JOIN_LEAD : LANDMARK_PITCH - SPACE_W;
      edge += lead;
    }
    out.push(edge + width / 2);
    edge += width;
    previous = item;
  });
  return out;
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
function LandmarkArt({ sprite }: { sprite: LandmarkSprite }) {
  const ref = useRef<HTMLSpanElement>(null);
  useLitCells(ref);
  return (
    <span ref={ref} data-scope="switcher" data-part="thumb">
      <PixelSprite sprite={sprite} />
    </span>
  );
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
    <span ref={ref} data-scope="switcher" data-part="voice" aria-hidden="true">
      <i />
      <i />
      <i />
    </span>
  );
}

// ---------------------------------------------------------------------------
// The "you are here" light column.

function Beacon({ height, rise }: { height: number; rise: boolean }) {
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
      aria-hidden="true"
      style={{ "--_height": `${height}px` } as CSSProperties}
    >
      <span ref={column} data-scope="switcher" data-part="beacon-column">
        <span ref={bands} data-scope="switcher" data-part="beacon-bands">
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

function spriteOf(item: SwitcherSpaceItem): LandmarkSprite {
  return item.syncing !== null ? SCAFFOLD : landmarkSprite(derivePlace(item.place));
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
          data-scope="switcher"
          data-part="item"
          data-syncing={item.syncing === null ? undefined : ""}
          data-refreshing={item.refreshing ? "" : undefined}
          {...bindings}
          ref={(node) => {
            bindings.ref(node);
            if (node !== null) setAnchor(node);
          }}
        >
          <span data-scope="switcher" data-part="thumb-frame" aria-hidden="true">
            <LandmarkArt sprite={spriteOf(item)} />
            {!current && mentions !== null && (
              <span data-scope="switcher" data-part="badge" data-kind="count" data-type="badge">
                {formatCount(mentions)}
              </span>
            )}
            {item.voiceLive === true && <LiveBars />}
          </span>
          <span data-scope="switcher" data-part="label" aria-hidden="true" lang={userTextLang(item.name)}>
            {unread && <i data-scope="switcher" data-part="dot" />}
            <span data-scope="switcher" data-part="name">
              {item.name}
            </span>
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
              <span data-scope="switcher" data-part="thumb" data-glyph="">
                <Folder size={18} />
              </span>
            </span>
            <span data-scope="switcher" data-part="label" aria-hidden="true" lang={userTextLang(item.label)}>
              {item.unread !== null && item.unread > 0 && <i data-scope="switcher" data-part="dot" />}
              <span data-scope="switcher" data-part="name">
                {item.label}
              </span>
              <b data-scope="switcher" data-part="count" data-numeric="">
                {formatCount(item.children.length)}
              </b>
            </span>
          </button>
        </HubTooltip>
      );
    case "create":
    case "join":
      return (
        <HubTooltip content={bindings["aria-label"]}>
          <button type="button" data-scope="switcher" data-part="item" {...bindings}>
            <span data-scope="switcher" data-part="thumb-frame" aria-hidden="true">
              <LandmarkArt sprite={item.kind === "create" ? CRANE : DOOR} />
            </span>
            <span data-scope="switcher" data-part="label" aria-hidden="true">
              <span data-scope="switcher" data-part="name">
                {item.kind === "create" ? text.create : text.join}
              </span>
            </span>
          </button>
        </HubTooltip>
      );
  }
}

function MoreEntry({ props }: { props: SpaceSwitcherProps }) {
  const bindings = props.moreProps();
  const attention = [...props.hidden].some((index) => {
    const item = props.items[index];
    return item?.kind === "space" && ((item.unread ?? 0) > 0 || (item.attention ?? 0) > 0);
  });
  return (
    <HubTooltip content={bindings["aria-label"]}>
      <button type="button" data-scope="switcher" data-part="item" data-action="more" {...bindings}>
        <span data-scope="switcher" data-part="label" aria-hidden="true">
          {attention && <i data-scope="switcher" data-part="dot" />}
          <span data-scope="switcher" data-part="name" data-numeric="">
            +{formatCount(props.hidden.size)}
          </span>
        </span>
      </button>
    </HubTooltip>
  );
}

/** The room from the skyline's start to the search plate, less the kept gap. */
function availableWidth(list: HTMLElement): number {
  const bar = list.closest<HTMLElement>('[data-scope="shell"][data-part="titlebar"]');
  const search = bar?.querySelector<HTMLElement>('[data-scope="search-pill"][data-part="root"]') ?? null;
  const start = list.getBoundingClientRect().left;
  const end = search?.getBoundingClientRect().left ?? bar?.getBoundingClientRect().right ?? start;
  return end - start - TRAIL_ROOM;
}

const NO_WINDOW = { width: 1440, height: 900 };

export function SpaceSwitcher(props: SpaceSwitcherProps) {
  const { messages } = useI18n();
  const list = useRef<HTMLUListElement>(null);
  const { items, currentId, orientation, status, hidden, onOverflow } = props;
  const currentIndex = currentId === null ? -1 : items.findIndex((item) => item.id === currentId);
  const size = useSyncExternalStore(windowSizeStore.subscribe, windowSizeStore.getSnapshot, () => NO_WINDOW);
  // The portal's pictures of every Space, made at idle ahead of any travel (the current one first).
  const look = useStore(appliedAppearanceStore, (state) => state.effective.look);
  const dpr = useStore(appliedAppearanceStore, (state) => state.effective.dpr);
  const spaces = items.filter((item): item is SwitcherSpaceItem => item.kind === "space" && item.syncing === null);
  const ordered = [...spaces].sort((a, b) => Number(b.id === currentId) - Number(a.id === currentId));
  const placesKey = ordered.map((item) => placeKey(item.place)).join(",");
  const places = useRef(ordered.map((item) => item.place));
  places.current = ordered.map((item) => item.place);
  useEffect(() => {
    void effects.supported();
    return warmPictures(places.current, BAR_H, size, look, dpr);
  }, [placesKey, size, look, dpr]);

  // The light column rises whenever it moves, never at the first paint.
  const settled = useRef(false);
  useEffect(() => {
    settled.current = true;
  }, []);

  const layout = useRef({ currentIndex, onOverflow });
  useLayoutEffect(() => {
    layout.current = { currentIndex, onOverflow };
  });

  // What fits is measured by the observer's first report (after layout, before paint), never in the commit.
  useLayoutEffect(() => {
    const element = list.current;
    if (element === null) return undefined;
    const bar = element.closest('[data-scope="shell"][data-part="titlebar"]');
    const measure = () => {
      const { currentIndex: current, onOverflow: report } = layout.current;
      const sizes = items.map(boxWidth);
      const gap = LANDMARK_PITCH - SPACE_W;
      report(overflowingItems(sizes, gap, availableWidth(element), ACTION_W + gap, current));
    };
    const observer = new ResizeObserver(measure);
    observer.observe(element);
    if (bar !== null) observer.observe(bar);
    return () => observer.disconnect();
  }, [items, currentIndex, status]);

  const first = LANDMARK_FIRST_X;
  const xs = centres(items, hidden, first);
  const offset = first - SPACE_W / 2;
  const baseOf = (x: number) => (Number.isNaN(x) ? 0 : size.width > 0 ? horizonY(x, size.width) : 60);
  const moreX = (() => {
    const shown = xs.filter((x) => !Number.isNaN(x));
    const last = shown.length === 0 ? offset : Math.max(...shown) + SPACE_W / 2;
    return last + (LANDMARK_PITCH - SPACE_W) + ACTION_W / 2;
  })();

  return (
    <ul ref={list} data-scope="switcher" data-part="list" data-orientation={orientation} data-status={status}>
      {status === "loading" &&
        Array.from({ length: SKELETON_ITEMS }, (_, index) => (
          <li key={`skeleton-${index}`} data-scope="switcher" data-part="entry" data-kind="skeleton" aria-hidden="true">
            <HubSkeleton shape="rect" width="short" />
          </li>
        ))}
      {status === "error" && (
        <li data-scope="switcher" data-part="entry" data-kind="error" role="alert">
          <span data-scope="switcher" data-part="error" data-type="caption">
            {messages.shell.switcher.error}
          </span>
          <HubButton size="xs" variant="ghost" onClick={props.onRetry}>
            {messages.shell.switcher.retry}
          </HubButton>
        </li>
      )}
      {items.map((item, index) => {
        const x = xs[index];
        const horizon = baseOf(x);
        const style = {
          "--_x": `${Number.isNaN(x) ? 0 : x - offset}px`,
          "--_horizon": `${horizon}px`,
        } as CSSProperties;
        return (
          <li
            key={item.id}
            data-scope="switcher"
            data-part="entry"
            data-kind={item.kind}
            data-index={index}
            data-current={item.id === currentId ? "" : undefined}
            data-overflow={hidden.has(index) ? "" : undefined}
            inert={hidden.has(index) || undefined}
            style={style}
          >
            {item.id === currentId && <Beacon height={horizon} rise={settled.current} />}
            <SwitcherEntry props={props} index={index} />
          </li>
        );
      })}
      <li
        data-scope="switcher"
        data-part="entry"
        data-kind="more"
        data-overflow={hidden.size === 0 ? "" : undefined}
        inert={hidden.size === 0 || undefined}
        style={{ "--_x": `${moreX - offset}px`, "--_horizon": `${baseOf(moreX)}px` } as CSSProperties}
      >
        <MoreEntry props={props} />
      </li>
    </ul>
  );
}
