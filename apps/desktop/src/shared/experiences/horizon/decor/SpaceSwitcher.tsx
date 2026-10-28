import { anatomyProps } from "../../../ui/anatomy";
// Horizon's arc (design-system 4.4 "Horizon arc", the signature; the mockup's
// `.ring` and `.beacon`): every Space stands on the globe's limb as a beacon,
// the one in focus at the apex, the rest spaced by the fisheye of
// `beaconPose` (58 / 40 / 32 / 24 / 18 / 14 px, one 58 px box scaled by
// transform). The focused beacon has a halo, a dashed orbit with a sun
// satellite turning in 26 s (ambient) and a larger label; labels fade beyond
// |k| 2.15, beacons beyond 2.35. Counts are ember badges, live voice a green
// disc with audio lines, and a new message sends one sonar ring from its
// Space's beacon. Groups stand on the arc too, with a folder lens.
//
// Many Spaces scroll along the arc (owner 2026-09-29): the focus is the
// current Space; keyboard focus inside the arc re-centres it on the focused
// beacon, and the mouse wheel over the arc steps it along, so every Space can
// be reached. Beacons beyond reach (|k| > 2.9) fade out at the arc's ends
// (`data-far`): the pointer passes through them, the arrow keys still reach
// them and bring each to the apex. When the focus moves, every beacon glides
// to its new place on the arc (transform and opacity transitions on the
// look's `--spring-ring`). Create and join are the glass pills beside "Jump
// to" in the original mockup; the actions now continue the dock's trailing arc. Behaviour is the
// host's: every item spreads `useSwitcherItem` on its one button.

import { AudioLines, Link2, Plus, RotateCcw } from "lucide-react";
import {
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
import { useAmbientLoop } from "../../../ui/motion/ambientPolicy";
import { HubHoverCard } from "../../../ui/overlay/HubHoverCard";
import { HubButton } from "../../../ui/primitive/HubButton";
import { HubTooltip } from "../../../ui/primitive/HubTooltip";
import { arcY, beaconPose, poseProperties, type BeaconPose } from "../geometry";
import { ORBIT_MS, sonarAnimation } from "../portal/curves";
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
        <img data-scope="horizon-beacon" data-part="picture" src={picture} alt="" draggable={false} className="hub-has-scope hub-scope-horizon-beacon hub-has-part hub-part-picture" />
      )}
    </span>
  );
}

function BeaconEntry({
  props,
  index,
  pose,
  onFocusBeacon,
}: {
  props: SpaceSwitcherProps;
  index: number;
  pose: BeaconPose;
  onFocusBeacon(): void;
}) {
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
      if (document.activeElement?.matches(":focus-visible") === true) onFocusBeacon();
    },
  };
  if (item.kind !== "space" && item.kind !== "group") return null;
  const name = item.kind === "space" ? item.name : item.label;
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
    <li
      data-scope="switcher"
      data-part="entry"
      data-kind={item.kind}
      data-index={index}
      data-far={pose.reachable ? undefined : ""}
      data-arc=""
      style={item.kind === "group" ? { ...poseStyle(pose), ...folderTintStyle(item.folderId) } : poseStyle(pose)} className="hub-has-scope hub-scope-switcher hub-has-part hub-part-entry"
    >
      <span data-scope="horizon-beacon" data-part="halo" aria-hidden="true" className="hub-has-scope hub-scope-horizon-beacon hub-has-part hub-part-halo" />
      {pose.act > 0 && <Orbit />}
      {item.kind === "space" ? (
        <HubHoverCard
          label={item.name}
          size="sm"
          placement="bottom"
          content={<Peek item={item} anchor={null} />}
        >
          {beacon}
        </HubHoverCard>
      ) : (
        <HubTooltip content={item.label}>{beacon}</HubTooltip>
      )}

      {item.kind === "space" && item.voiceLive === true && (
        <span data-scope="horizon-beacon" data-part="voice" aria-hidden="true" className="hub-has-scope hub-scope-horizon-beacon hub-has-part hub-part-voice">
          <AudioLines size={10} />
        </span>
      )}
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

/** Trailing outlined planets continue the dock; both remain keyboard reachable. */
function ActionPlanet({ props, index, x, y }: { props: SpaceSwitcherProps; index: number; x: number; y: number }) {
  const bindings = useSwitcherItem(props, index);
  const create = props.items[index].kind === "create";
  return <li data-scope="switcher" data-part="entry" data-kind={props.items[index].kind}
    data-index={index} data-arc-action="" style={{ left: x - 20, top: y - 20 }}
    className="hub-scope-switcher hub-part-entry">
    <HubTooltip content={bindings["aria-label"]}>
      <button type="button" {...anatomyProps("button", { "data-scope": "switcher", "data-part": "item",
        "data-action": "", ...bindings })}>
        {create ? <Plus size={20} aria-hidden="true" /> : <Link2 size={20} aria-hidden="true" />}
        {!props.items.some(item => item.kind === "space" || item.kind === "group") && <span data-dock-action-name="" aria-hidden="true">{bindings["aria-label"]}</span>}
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
    // Coalesced to one update a frame, from the last size observed.
    let frame = 0;
    let latest = 0;
    const observer = new ResizeObserver(([entry]) => {
      if (entry === undefined || entry.contentRect.width <= 0) return;
      latest = entry.contentRect.width;
      if (frame !== 0) return;
      frame = requestAnimationFrame(() => {
        frame = 0;
        setWidth(latest);
      });
    });
    observer.observe(element);
    return () => {
      cancelAnimationFrame(frame);
      observer.disconnect();
    };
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

  // The backdrop's exact horizon geometry remains unchanged. Only its empty spacer goes.
  useLayoutEffect(() => {
    const element = list.current;
    const layout = element?.closest<HTMLElement>('[data-layout="horizon"]');
    if (!element || !layout) return;
    const measure = () => {
      let bottom = 0;
      for (const entry of element.querySelectorAll<HTMLElement>('[data-arc]:not([data-far])')) {
        const label = entry.querySelector<HTMLElement>('[data-scope="horizon-beacon"][data-part="label"]');
        const css = getComputedStyle(entry);
        // Reserve the destination pose, even while a formerly hidden label fades in.
        // Its animated opacity can still be zero during this resize measurement.
        if (!label || parseFloat(css.getPropertyValue("--lab")) < 0.05) continue;
        bottom = Math.max(bottom, entry.offsetTop + parseFloat(css.getPropertyValue("--hy"))
          + parseFloat(css.getPropertyValue("--hs")) * 29 + 2 + label.offsetHeight);
      }
      if (arc.length === 0) for (const entry of element.querySelectorAll<HTMLElement>('[data-arc-action]')) {
        const label = entry.querySelector<HTMLElement>('[data-dock-action-name]');
        if (label) bottom = Math.max(bottom, entry.offsetTop + 42 + label.offsetHeight);
      }
      layout.style.setProperty("--hub-layout-switcher-extent", `${Math.ceil(bottom)}px`);
    };
    const observer = new ResizeObserver(measure);
    for (const label of element.querySelectorAll('[data-scope="horizon-beacon"][data-part="label"], [data-dock-action-name]')) observer.observe(label);
    let live = true; void document.fonts.ready.then(() => { if (live) measure(); }); measure();
    return () => { live = false; observer.disconnect(); };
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
      {arc.map((itemIndex, position) => (
        <BeaconEntry
          key={items[itemIndex].id}
          props={props}
          index={itemIndex}
          pose={beaconPose(position - center, width)}
          onFocusBeacon={() => setMoved(position)}
        />
      ))}
      {actions.map((itemIndex, position) => {
        const lastVisible = Math.min(2, Math.max(0, arc.length - 1 - center));
        const tail = arc.length ? beaconPose(lastVisible, width).x : width / 2 - 84;
        const x = tail + (arc.length ? 48 * (position + 1) : 168 * position);
        return <ActionPlanet key={items[itemIndex].id} props={props} index={itemIndex}
          x={x} y={arcY(x, width)} />;
      })}
    </ul>
  );
}
