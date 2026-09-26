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
// The focus is the current Space; keyboard focus inside the arc re-centres it
// on the focused beacon, and the mouse wheel over a beacon steps it along the
// arc, so every Space can be reached. Beacons beyond reach (|k| > 2.9) are
// the hidden items of the overflow contract (inert, reported to the host);
// "More" lists them. When the focus moves, every beacon glides to its new
// place on the arc (transform and opacity transitions on the look's
// `--spring-ring`). Create, join and More are the glass pills beside "Jump
// to" (the mockup's new-Space pill). Behaviour is the host's: every item
// spreads `useSwitcherItem` on its one button.

import { AudioLines, Folder, Link2, MoreHorizontal, Plus, RotateCcw } from "lucide-react";
import {
  useEffect,
  useLayoutEffect,
  useRef,
  useState,
  type CSSProperties,
  type FocusEvent,
  type WheelEvent,
} from "react";

import type { SwitcherItem, SwitcherSpaceItem } from "../../../../app/shell/switcherModel";
import { useSwitcherItem } from "../../../../app/shell/useSwitcherItem";
import { useI18n } from "../../../../i18n/I18nProvider";
import { useDecor, type SpaceSwitcherProps } from "../../../theme/decorSlots";
import { userTextLang } from "../../../theme/userTextLang";
import { useAmbientLoop } from "../../../ui/motion/ambientPolicy";
import { HubHoverCard } from "../../../ui/overlay/HubHoverCard";
import { HubButton } from "../../../ui/primitive/HubButton";
import { HubTooltip } from "../../../ui/primitive/HubTooltip";
import { BEACON_REACH, beaconPose, poseProperties, type BeaconPose } from "../geometry";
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
    <span data-scope="horizon-beacon" data-part="orbit" aria-hidden="true">
      <span ref={ring} data-part="orbit-turn">
        <svg viewBox="0 0 100 100" focusable="false">
          <circle data-part="orbit-ring" cx="50" cy="50" r="47" />
          <circle data-part="orbit-sun" cx="50" cy="3" r="3" />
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
  const url = useLens(item.place);
  return (
    <span data-scope="horizon-beacon" data-part="lens">
      {url === null ? (
        <span data-scope="horizon-beacon" data-part="code" lang={userTextLang(item.name)}>
          {item.code}
        </span>
      ) : (
        <img data-scope="horizon-beacon" data-part="picture" src={url} alt="" draggable={false} />
      )}
    </span>
  );
}

function BeaconEntry({
  props,
  index,
  pose,
  hidden,
  onFocusBeacon,
}: {
  props: SpaceSwitcherProps;
  index: number;
  pose: BeaconPose;
  hidden: boolean;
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
  const lang = userTextLang(name);
  const beacon = (
    <button type="button" data-scope="switcher" data-part="item" data-beacon={item.kind} {...bindings}>
      {item.kind === "space" ? (
        <SpaceLens item={item} />
      ) : (
        <span data-scope="horizon-beacon" data-part="lens" data-glyph="">
          <Folder size={22} aria-hidden="true" />
        </span>
      )}
      <span ref={sonar} data-scope="horizon-beacon" data-part="sonar" aria-hidden="true" />
    </button>
  );
  return (
    <li
      data-scope="switcher"
      data-part="entry"
      data-kind={item.kind}
      data-index={index}
      data-overflow={hidden ? "" : undefined}
      inert={hidden || undefined}
      data-arc=""
      style={poseStyle(pose)}
    >
      <span data-scope="horizon-beacon" data-part="halo" aria-hidden="true" />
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
      {unread !== null && unread > 0 && (
        <span data-scope="horizon-beacon" data-part="badge" aria-hidden="true">
          {formatCount(unread)}
        </span>
      )}
      {item.kind === "group" && (unread === null || unread === 0) && (
        <span data-scope="horizon-beacon" data-part="badge" data-kind="count" aria-hidden="true">
          {formatCount(item.children.length)}
        </span>
      )}
      {item.kind === "space" && item.voiceLive === true && (
        <span data-scope="horizon-beacon" data-part="voice" aria-hidden="true">
          <AudioLines size={10} />
        </span>
      )}
      <span data-scope="horizon-beacon" data-part="label" aria-hidden="true" lang={lang}>
        {name}
      </span>
    </li>
  );
}

/** Create and join: the glass pills beside "Jump to". */
function ActionPill({ props, index }: { props: SpaceSwitcherProps; index: number }) {
  const bindings = useSwitcherItem(props, index);
  const create = props.items[index].kind === "create";
  return (
    <li data-scope="switcher" data-part="entry" data-kind={props.items[index].kind} data-index={index}>
      <HubTooltip content={bindings["aria-label"]}>
        <button type="button" data-scope="switcher" data-part="item" data-pill="" data-action="" {...bindings}>
          {create ? <Plus size={17} aria-hidden="true" /> : <Link2 size={16} aria-hidden="true" />}
        </button>
      </HubTooltip>
    </li>
  );
}

function MorePill({ props }: { props: SpaceSwitcherProps }) {
  const bindings = props.moreProps();
  const count = props.hidden.size;
  const attention = [...props.hidden].some((index) => {
    const item = props.items[index];
    return (item?.kind === "space" || item?.kind === "group") && item.unread !== null && item.unread > 0;
  });
  return (
    <li
      data-scope="switcher"
      data-part="entry"
      data-kind="more"
      data-overflow={count === 0 ? "" : undefined}
      inert={count === 0 || undefined}
    >
      <HubTooltip content={bindings["aria-label"]}>
        <button type="button" data-scope="switcher" data-part="item" data-pill="" data-action="" {...bindings}>
          {count > 0 ? (
            <span data-scope="horizon-beacon" data-part="more">+{formatCount(count)}</span>
          ) : (
            <MoreHorizontal size={16} aria-hidden="true" />
          )}
          {attention && <span data-scope="horizon-beacon" data-part="dot" aria-hidden="true" />}
        </button>
      </HubTooltip>
    </li>
  );
}

/** The item indices beyond reach of `center` on the arc (never the current Space's). */
export function arcOverflow(arcIndices: readonly number[], center: number, current: number): number[] {
  return arcIndices.filter(
    (itemIndex, position) => itemIndex !== current && Math.abs(position - center) > BEACON_REACH,
  );
}

export function SpaceSwitcher(props: SpaceSwitcherProps) {
  const { messages } = useI18n();
  const list = useRef<HTMLUListElement>(null);
  const { items, currentId, status, hidden, onOverflow } = props;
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

  const overflow = arcOverflow(arc, center, currentIndex);
  const overflowKey = overflow.join(",");
  const report = useRef(onOverflow);
  report.current = onOverflow;
  useLayoutEffect(() => {
    report.current(overflowKey === "" ? [] : overflowKey.split(",").map(Number));
  }, [overflowKey]);

  const wheel = useRef(0);
  const onWheel = (event: WheelEvent<HTMLUListElement>) => {
    if (arc.length === 0) return;
    wheel.current += event.deltaY;
    if (Math.abs(wheel.current) < WHEEL_STEP) return;
    const step = wheel.current > 0 ? 1 : -1;
    wheel.current = 0;
    setMoved(Math.max(0, Math.min(arc.length - 1, center + step)));
  };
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
      onWheel={onWheel}
      onBlur={onBlur}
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
            style={poseStyle(beaconPose(index - 2, width))}
          >
            <span data-scope="horizon-beacon" data-part="skeleton" />
          </li>
        ))}
      {status === "error" && (
        <li data-scope="switcher" data-part="entry" data-kind="error" role="alert">
          <span data-scope="switcher" data-part="error" data-type="caption">
            {messages.shell.switcher.error}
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
          hidden={hidden.has(itemIndex)}
          onFocusBeacon={() => setMoved(position)}
        />
      ))}
      {actions.map((itemIndex) => (
        <ActionPill key={items[itemIndex].id} props={props} index={itemIndex} />
      ))}
      <MorePill props={props} />
    </ul>
  );
}
