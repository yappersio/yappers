import { anatomyProps } from "../../../ui/anatomy";
// A Space switch glides every beacon along the arc to its new pose. Keyboard
// focus and wheel scrolling bring distant beacons to its apex.

import { AudioLines, Link2, Plus, RotateCcw } from "lucide-react";
import {
  memo,
  useEffect,
  useLayoutEffect,
  useRef,
  useState,
  type CSSProperties,
  type FocusEvent,
} from "react";

import type { SwitcherItem, SwitcherSpaceItem } from "../../../../app/shell/switcherModel";
import { useSwitcherItem } from "../../../../app/shell/useSwitcherItem";
import { createScrollingMark, listenBandWheel } from "../../../../app/shell/useSwitcherScroller";
import { useSpaceIconUrl } from "../../../../features/scopedSpaces/spaceImages";
import { useI18n } from "../../../../i18n/I18nProvider";
import { FolderArtGlyph, folderTintStyle } from "../../../../features/dock/FolderArt";
import { useDecor, type SpaceSwitcherProps } from "../../../theme/decorSlots";
import { tokenTime } from "../../../ui/overlay/useHubFloating";
import { useAmbientLoop } from "../../../ui/motion/ambientPolicy";
import { SpaceHover } from "../../../../app/shell/SpaceHover";
import { HubButton } from "../../../ui/primitive/HubButton";
import { HubTooltip } from "../../../ui/primitive/HubTooltip";
import { arcActionLimit, arcY, beaconPose, BEACON_REACH, poseProperties, type BeaconPose } from "../geometry";
import { ORBIT_MS, sonarAnimation } from "../portal/curves";
import { followSurfaceVisibility, surfaceCovered } from "../../../ui/portal/surfaceVisibility";
import { useLens } from "./useLens";

const SKELETON_BEACONS = 5;
/** Wheel travel that moves the focus one beacon (a mouse notch is about 100). */
const WHEEL_STEP = 60;

function formatCount(value: number): string {
  return value > 99 ? "99+" : String(value);
}

/** A beacon's pose as its inline style. */
function poseStyle(pose: BeaconPose): CSSProperties {
  return { ...poseProperties(pose), zIndex: pose.z } as CSSProperties;
}

/**
 * The arc's band: the box around its beacons and their labels, up to the window's top edge (the
 * list itself spans the window, and the labels hang below their beacons' boxes).
 */
function arcBand(list: HTMLElement) {
  let band: { left: number; right: number; top: number; bottom: number } | null = null;
  const parts = list.querySelectorAll<HTMLElement>(
    '[data-part="entry"][data-arc]:not([data-far]) :is([data-part="item"], [data-part="label"])');
  for (const entry of parts) {
    const rect = entry.getBoundingClientRect();
    if (rect.width === 0) continue;
    band = band === null ? { left: rect.left, right: rect.right, top: rect.top, bottom: rect.bottom } : {
      left: Math.min(band.left, rect.left), right: Math.max(band.right, rect.right),
      top: Math.min(band.top, rect.top), bottom: Math.max(band.bottom, rect.bottom),
    };
  }
  return band === null ? null : { ...band, top: 0 };
}

function isArcItem(item: SwitcherItem): boolean {
  return item.kind === "space" || item.kind === "group";
}

/**
 * The focused beacon's orbit: a dashed ring and a sun satellite turning in
 * 26 s (ambient `decor`). The turn is a box's around the drawing, since the
 * compositor cannot run a transform on an SVG element.
 */
function Orbit() {
  const ring = useRef<HTMLSpanElement>(null);
  useAmbientLoop("decor", ring, (element) => [
    element.animate([{ transform: "rotate(0deg)" }, { transform: "rotate(360deg)" }], {
      duration: ORBIT_MS,
      iterations: Infinity,
      easing: "linear",
    }),
  ]);
  return (
    <span data-scope="horizon-beacon" data-part="orbit" aria-hidden="true" className="hub-has-scope hub-scope-horizon-beacon hub-has-part hub-part-orbit">
      <span ref={ring} data-part="orbit-turn" className="hub-has-part hub-part-orbit-turn">
        <svg viewBox="0 0 100 100" focusable="false">
          <circle data-part="orbit-ring" cx="50" cy="50" r="47" className="hub-has-part hub-part-orbit-ring" />
          <circle data-part="orbit-sun" cx="50" cy="3" r="3" className="hub-has-part hub-part-orbit-sun" />
        </svg>
      </span>
    </span>
  );
}

/** One sonar ring when the Space's unread count grows (a message arrived there). */
function useSonar(unread: number | null) {
  const sonar = useRef<HTMLSpanElement>(null);
  const previous = useRef(unread);
  useEffect(() => {
    const before = previous.current;
    previous.current = unread;
    const element = sonar.current;
    if (element === null || unread === null || before === null || unread <= before) return;
    if (document.documentElement.dataset.hubMotion === "reduced") return;
    sonarAnimation(element);
  }, [unread]);
  return sonar;
}

function SpaceLens({ item }: { item: SwitcherSpaceItem }) {
  // The Space's uploaded icon (test round 1, T9) takes the lens once it is there.
  const icon = useSpaceIconUrl(item.spaceId);
  const url = useLens(item.place);
  const picture = icon ?? url;
  return (
    <span data-scope="horizon-beacon" data-part="lens" className="hub-has-scope hub-scope-horizon-beacon hub-has-part hub-part-lens">
      {picture === null ? (
        <span data-scope="horizon-beacon" data-part="code" data-user-text="" className="hub-has-scope hub-scope-horizon-beacon hub-has-part hub-part-code">
          {item.code}
        </span>
      ) : (
        <img data-scope="horizon-beacon" data-part="picture" src={picture} alt="" decoding="async" draggable={false} className="hub-has-scope hub-scope-horizon-beacon hub-has-part hub-part-picture" />
      )}
    </span>
  );
}

interface BeaconProps {
  props: SpaceSwitcherProps;
  index: number;
  /** The beacon's place on the arc, which a step does not change. */
  position: number;
  onFocusBeacon(position: number): void;
}

/**
 * The beacon itself: its button, peek and voice mark. It reads no pose, so a step of the arc
 * (a new pose for every beacon) re-renders only the entries' boxes, not 200 beacons' parts.
 */
const BeaconBody = memo(function BeaconBody({ props, index, position, onFocusBeacon }:
  BeaconProps) {
  const base = useSwitcherItem(props, index);
  const Peek = useDecor("SpacePeek");
  const item = props.items[index];
  const unread = item.kind === "space" || item.kind === "group" ? item.unread : null;
  const sonar = useSonar(unread);
  // Only keyboard focus moves the arc: a click travels from where the beacon stands.
  const bindings = {
    ...base,
    onFocus() {
      base.onFocus();
      if (document.activeElement?.matches(":focus-visible") === true) onFocusBeacon(position);
    },
  };
  if (item.kind !== "space" && item.kind !== "group") return null;
  const beacon = (
    <button type="button" {...anatomyProps("button", {
"data-scope": "switcher",
"data-part": "item",
"data-beacon": item.kind,
...(bindings)
})}>
      {item.kind === "space" ? (
        <SpaceLens item={item} />
      ) : (
        <span data-scope="horizon-beacon" data-part="lens" data-glyph="" className="hub-has-scope hub-scope-horizon-beacon hub-has-part hub-part-lens">
          <FolderArtGlyph accountId={props.accountId} folderId={item.folderId} size={22} spaces={item.children} />
        </span>
      )}
      <span ref={sonar} data-scope="horizon-beacon" data-part="sonar" aria-hidden="true" className="hub-has-scope hub-scope-horizon-beacon hub-has-part hub-part-sonar" />
      {unread !== null && unread > 0 && (
        <span data-scope="horizon-beacon" data-part="badge"
          aria-hidden="true"
          className="hub-has-scope hub-scope-horizon-beacon hub-has-part hub-part-badge">
          {formatCount(unread)}
        </span>
      )}
    </button>
  );
  return (
    <>
      {item.kind === "space" ? (
        <SpaceHover item={item}
          label={item.name}
          size="sm"
          placement="bottom"
          content={<Peek item={item} anchor={null} />}
        >
          {beacon}
        </SpaceHover>
      ) : (
        <HubTooltip content={item.label}>{beacon}</HubTooltip>
      )}
      {item.kind === "space" && item.voiceLive === true && (
        <span data-scope="horizon-beacon" data-part="voice" aria-hidden="true" className="hub-has-scope hub-scope-horizon-beacon hub-has-part hub-part-voice">
          <AudioLines size={10} />
        </span>
      )}
    </>
  );
});

function samePose(a: BeaconPose, b: BeaconPose): boolean {
  return a.x === b.x && a.y === b.y && a.scale === b.scale;
}

/**
 * One arc entry at its pose. A beacon unseen where it stands and where it goes is still: it
 * keeps the pose it has, since rewriting 200 unseen poses would restyle every beacon's parts
 * on each step. One coming back into sight glides from the pose it was given last.
 */
function BeaconEntry({ pose, ...beacon }: BeaconProps & { pose: BeaconPose }) {
  const entry = useRef<HTMLLIElement>(null);
  // The committed pose in the DOM, written only in the layout effect and read while rendering,
  // so a still beacon writes nothing new.
  const written = useRef<BeaconPose | null>(null);
  // The pose this beacon was given at the last commit, shown or kept.
  const given = useRef<BeaconPose | null>(null);
  const kept = written.current;
  const still = kept !== null && kept.opacity === 0 && pose.opacity === 0;
  const shown = still ? kept : pose;
  useLayoutEffect(() => {
    const element = entry.current, last = given.current;
    written.current = shown;
    given.current = pose;
    // A pose it was given while seen is the one it shows; only a kept, unseen one is stale.
    if (element === null || kept === null || last === null || still || kept.opacity > 0 ||
      samePose(kept, last)) return;
    // Still fading out from a quick step: snapping now would cut that fade.
    if (parseFloat(getComputedStyle(element).opacity) > 0) return;
    // Stand at the pose it was given last for one style pass, then take the pose React wrote.
    const style = element.getAttribute("style") ?? "";
    for (const [name, value] of Object.entries(poseProperties(last))) {
      element.style.setProperty(name, value);
    }
    element.dataset.still = "";
    void getComputedStyle(element).opacity;
    element.setAttribute("style", style);
    delete element.dataset.still;
  });
  const item = beacon.props.items[beacon.index];
  if (item.kind !== "space" && item.kind !== "group") return null;
  const name = item.kind === "space" ? item.name : item.label;
  return (
    <li
      ref={entry}
      data-scope="switcher"
      data-part="entry"
      data-kind={item.kind}
      data-index={beacon.index}
      data-far={shown.reachable ? undefined : ""}
      data-arc=""
      style={item.kind === "group"
        ? { ...poseStyle(shown), ...folderTintStyle(item.folderId) } : poseStyle(shown)}
      className="hub-has-scope hub-scope-switcher hub-has-part hub-part-entry"
    >
      <span data-scope="horizon-beacon" data-part="halo" aria-hidden="true"
        className="hub-has-scope hub-scope-horizon-beacon hub-has-part hub-part-halo" />
      {shown.act > 0 && <Orbit />}
      <BeaconBody {...beacon} />
      <span data-scope="horizon-beacon" data-part="label" aria-hidden="true" data-user-text="" className="hub-has-scope hub-scope-horizon-beacon hub-has-part hub-part-label">
        {/* The text is its own box, so a long name ends in an ellipsis while the label's pool
            (its ::before) keeps its soft edge (THEME2: no label runs into its neighbour's). */}
        <span data-scope="horizon-beacon" data-part="label-text" className="hub-has-scope hub-scope-horizon-beacon hub-has-part hub-part-label-text">
          {name}
        </span>
      </span>
    </li>
  );
}

/** An arc action's box (px), and the least room before it. */
const ACTION_PX = 40;
const ACTION_GAP_PX = 8;

/**
 * The centre x of the add tile (create and join share it, decision 2026-11-25): the arc's next slot
 * after the last beacon in sight, as far from it as two beacons are from each other (0.0.1 test
 * #125).
 */
function actionX(lastVisible: number, width: number): number {
  const tail = beaconPose(lastVisible, width);
  const before = beaconPose(lastVisible - 1, width);
  const gap = Math.max(ACTION_GAP_PX, tail.x - tail.size / 2 - (before.x + before.size / 2));
  return tail.x + tail.size / 2 + gap + ACTION_PX / 2;
}

/**
 * Trailing outlined planets continue the dock; both remain keyboard reachable. Their names show
 * below and towards the arc's free end, never over the last beacon's name.
 */
function ActionPlanet({ props, index, x, y }: { props: SpaceSwitcherProps; index: number; x: number; y: number }) {
  const bindings = useSwitcherItem(props, index);
  const create = props.items[index].kind === "create";
  return <li data-scope="switcher" data-part="entry" data-kind={props.items[index].kind}
    data-index={index} data-arc-action=""
    style={{ "--arc-action-x": `${x - ACTION_PX / 2}px`, "--arc-action-y": `${y - ACTION_PX / 2}px` } as CSSProperties}
    className="hub-scope-switcher hub-part-entry">
    <HubTooltip content={bindings["aria-label"]} placement="bottom-start"
      disabled={create && props.firstRunHint === "spaces"}>
      <button type="button" {...anatomyProps("button", { "data-scope": "switcher", "data-part": "item",
        "data-action": "", ...bindings })}>
        {create ? <Plus size={20} aria-hidden="true" /> : <Link2 size={20} aria-hidden="true" />}
      </button>
    </HubTooltip>
  </li>;
}

export function SpaceSwitcher(props: SpaceSwitcherProps) {
  const { messages } = useI18n();
  const list = useRef<HTMLUListElement>(null);
  const { items, currentId, status } = props;
  const arc = items.flatMap((item, index) => (isArcItem(item) ? [index] : []));
  const actions = items.flatMap((item, index) =>
    item.kind === "create" || item.kind === "join" ? [index] : [],
  );
  const currentIndex = currentId === null ? -1 : items.findIndex((item) => item.id === currentId);
  const currentPosition = arc.indexOf(currentIndex);

  // The arc spans the switcher's box (the window): measured by observation, never in a commit.
  const [width, setWidth] = useState(() => (typeof window === "undefined" ? 1_440 : window.innerWidth));
  useLayoutEffect(() => {
    const element = list.current;
    if (element === null) return undefined;
    let previous = 0;
    const observer = new ResizeObserver(([entry]) => {
      const next = entry?.contentRect.width;
      if (!next || next === previous) return;
      previous = next;
      setWidth(next);
    });
    observer.observe(element);
    return () => observer.disconnect();
  }, []);

  // The focus: the current Space, or the beacon the keyboard or the wheel moved to.
  // Outside any Space (Home) the arc rests on the last Space shown, else on its middle.
  const [moved, setMoved] = useState<number | null>(null);
  const resting = useRef<number | null>(null);
  if (currentPosition >= 0) resting.current = currentPosition;
  const last = Math.max(0, arc.length - 1);
  const rest = currentPosition >= 0 ? currentPosition : (resting.current ?? Math.floor(last / 2));
  const center = Math.min(last, moved ?? rest);
  useEffect(() => setMoved(null), [currentId]);
  // The farthest right the add tile may stand: the arc falls towards the window's corner, and
  // past this x the tile would sink into the panels' top edge (measured, below).
  const [actionLimit, setActionLimit] = useState<number | null>(null);

  // Size the lenses at their final physical resolution for sharp text and
  // icons. Invert the size change only while the entry glides to its centre.
  const diameters = useRef(new Map<HTMLElement, number>());
  const zooms = useRef(new WeakMap<HTMLElement, Animation>());
  useLayoutEffect(() => {
    const root = list.current;
    if (!root) return;
    const visible = new Map<HTMLElement, number>();
    const moves: { button: HTMLElement; ratio: number }[] = [];
    for (const entry of root.querySelectorAll<HTMLElement>("[data-arc]:not([data-far])")) {
      const button = entry.querySelector<HTMLElement>("[data-beacon]");
      if (!button) continue;
      const size = Number(entry.style.getPropertyValue("--hs"));
      const before = diameters.current.get(button);
      visible.set(button, size);
      if (before && size && before !== size) moves.push({ button, ratio: before / size });
    }
    diameters.current = visible;
    if (!moves.length || document.documentElement.dataset.hubMotion === "reduced" ||
        matchMedia("(prefers-reduced-motion: reduce)").matches) return;
    const duration = tokenTime(root, "--hub-motion-fixed-630");
    const easing = getComputedStyle(root).getPropertyValue("--horizon-spring-ring").trim() || "ease-out";
    for (const { button, ratio } of moves) {
      zooms.current.get(button)?.cancel();
      const animation = button.animate(
        [{ transform: "scale(" + ratio + ")" }, { transform: "none" }],
        { duration, easing },
      );
      zooms.current.set(button, animation);
    }
  }, [center, items, width]);

  // The backdrop's exact horizon geometry remains unchanged. Only its empty spacer goes.
  useLayoutEffect(() => {
    const element = list.current;
    const layout = element?.closest<HTMLElement>('[data-layout="horizon"]');
    if (!element || !layout) return;
    const measure = () => {
      if (surfaceCovered() || !layout.offsetWidth || !layout.offsetHeight) return;
      let bottom = 0;
      // Exact label heights: rounded ones plus the ceil below could miss a zoomed gutter.
      const scale = layout.getBoundingClientRect().width / layout.offsetWidth;
      if (!(scale > 0)) return;
      const tall = (label: HTMLElement) => label.getBoundingClientRect().height / scale;
      for (const entry of element.querySelectorAll<HTMLElement>('[data-arc]:not([data-far])')) {
        const label = entry.querySelector<HTMLElement>('[data-scope="horizon-beacon"][data-part="label"]');
        // The destination pose is the entry's own style (the computed one glides there).
        const css = entry.style;
        // Reserve the destination pose, even while a formerly hidden label fades in.
        // Its animated opacity can still be zero during this resize measurement.
        if (!label || parseFloat(css.getPropertyValue("--lab")) < 0.05) continue;
        bottom = Math.max(bottom, entry.offsetTop + parseFloat(css.getPropertyValue("--hy"))
          + parseFloat(css.getPropertyValue("--hs")) * 29 + 2 + tall(label));
      }
      // The empty dock's actions sit in the bar's row, or below 900 px in the orbit lane: the
      // panels start below the bar or below them.
      if (arc.length === 0) {
        const top = layout.getBoundingClientRect().top;
        const below = (node: Element) => (node.getBoundingClientRect().bottom - top) / scale;
        const bar = layout.querySelector('[data-scope="shell"][data-part="titlebar"]');
        for (const node of [bar, ...element.querySelectorAll('[data-arc-action]')]) {
          if (node) bottom = Math.max(bottom, below(node));
        }
      }
      if (!Number.isFinite(bottom) || bottom <= 0) return;
      const extent = `${Math.ceil(bottom)}px`;
      // The panels start one shell gutter below the extent (the layout's second row): the tile's
      // bottom stays a gap above them, so the add tile never sits on a panel's edge.
      if (arc.length > 0) {
        const gutter = parseFloat(getComputedStyle(layout).gridTemplateRows.split(" ")[1] ?? "") || 0;
        const lowest = Math.ceil(bottom) + gutter - ACTION_GAP_PX - ACTION_PX / 2;
        const limit = arcActionLimit(lowest, width, ACTION_PX);
        setActionLimit((previous) => (previous === limit ? previous : limit));
      }
      if (layout.style.getPropertyValue("--hub-layout-switcher-extent") !== extent) {
        layout.style.setProperty("--hub-layout-switcher-extent", extent);
      }
    };
    const observer = new ResizeObserver(measure);
    // Only the labels the measure reads: a far beacon's never reaches the extent.
    const labels = '[data-arc]:not([data-far]) [data-scope="horizon-beacon"][data-part="label"]';
    for (const label of element.querySelectorAll(labels)) observer.observe(label);
    // A resize across 900 px moves the empty dock between the bar and the lane.
    observer.observe(layout);
    let live = true;
    if (document.fonts.status !== "loaded") {
      void document.fonts.ready.then(() => { if (live) measure(); });
    }
    const stop = followSurfaceVisibility(measure);
    measure();
    return () => { live = false; stop(); observer.disconnect(); };
  }, [items, center, width]);

  // The wheel (or a touchpad's sideways swipe) anywhere over the arc's band steps the focus:
  // over a beacon, between beacons, over the labels. At either end it lets the page have it.
  const wheel = useRef(0);
  const step = useRef({ center, count: arc.length });
  step.current = { center, count: arc.length };
  useEffect(() => {
    const element = list.current;
    if (element === null) return undefined;
    const scrolling = createScrollingMark(element);
    const stop = listenBandWheel(element, () => arcBand(element), (event) => {
      const { center: at, count } = step.current;
      if (count === 0 || event.ctrlKey) return;
      const delta = Math.abs(event.deltaX) > Math.abs(event.deltaY) ? event.deltaX : event.deltaY;
      const direction = delta > 0 ? 1 : -1;
      if (at + direction < 0 || at + direction > count - 1) return;
      event.preventDefault();
      wheel.current += delta;
      if (Math.abs(wheel.current) < WHEEL_STEP) return;
      wheel.current = 0;
      scrolling.mark();
      setMoved(at + direction);
    });
    return () => {
      stop();
      scrolling.dispose();
    };
  }, []);
  // The add tile's centre on a non-empty arc: after the last place the wide arc shows (the dock's
  // spare room belongs to the places, and `+` then sits at its end), inside the window, and never
  // farther right than the panels' top edge allows.
  let arcTile: number | null = null;
  if (arc.length > 0 && actions.length > 0) {
    const lastVisible = Math.min(Math.floor(BEACON_REACH), Math.max(0, arc.length - 1 - center));
    const edge = ACTION_PX / 2 + 8;
    arcTile = Math.max(edge, Math.min(width - edge, actionLimit ?? Infinity, actionX(lastVisible, width)));
  }
  const onBlur = (event: FocusEvent<HTMLUListElement>) => {
    const next = event.relatedTarget;
    if (!(next instanceof Node) || !event.currentTarget.contains(next)) setMoved(null);
  };

  return (
    <ul
      ref={list}
      data-scope="switcher"
      data-part="list"
      data-orientation={props.orientation}
      data-status={status}
      onBlur={onBlur} className="hub-has-scope hub-scope-switcher hub-has-part hub-part-list"
    >
      {status === "loading" &&
        Array.from({ length: SKELETON_BEACONS }, (_, index) => (
          <li
            key={`skeleton-${index}`}
            data-scope="switcher"
            data-part="entry"
            data-kind="skeleton"
            data-arc=""
            aria-hidden="true"
            style={poseStyle(beaconPose(index - 2, width))} className="hub-has-scope hub-scope-switcher hub-has-part hub-part-entry"
          >
            <span data-scope="horizon-beacon" data-part="skeleton" className="hub-has-scope hub-scope-horizon-beacon hub-has-part hub-part-skeleton" />
          </li>
        ))}
      {status === "error" && (
        <li data-scope="switcher" data-part="entry" data-kind="error" role="alert" className="hub-has-scope hub-scope-switcher hub-has-part hub-part-entry">
          <span data-scope="switcher" data-part="error" data-type="caption" className="hub-has-scope hub-scope-switcher hub-has-part hub-part-error">
            {messages.scopedSpaces.errorMessage(props.errorCode ?? null)}
          </span>
          <HubButton
            size="xs"
            variant="ghost"
            icon={<RotateCcw size={14} aria-hidden="true" />}
            onClick={props.onRetry}
          >
            {messages.shell.switcher.retry}
          </HubButton>
        </li>
      )}
      {arc.map((itemIndex, position) => {
        const pose = beaconPose(position - center, width);
        // A place right of the add tile's spot fades out like one beyond reach: the tile ends the
        // dock, and the wheel or the keys bring that place back towards the apex.
        const covered = arcTile !== null && position > center &&
          pose.x + pose.size / 2 > arcTile - ACTION_PX / 2 - ACTION_GAP_PX;
        return (
          <BeaconEntry
            key={items[itemIndex].id}
            props={props}
            index={itemIndex}
            position={position}
            pose={covered ? { ...pose, opacity: 0, badge: 0, label: 0, reachable: false } : pose}
            onFocusBeacon={setMoved}
          />
        );
      })}
      {actions.map((itemIndex, position) => {
        const x = arcTile ?? width / 2 - 84 + 168 * position;
        return <ActionPlanet key={items[itemIndex].id} props={props} index={itemIndex}
          x={x} y={arcY(x, width)} />;
      })}
    </ul>
  );
}
