import { anatomyProps } from "../../../ui/anatomy";
// Horizon's packed header dock: native beacon lenses, unread badges, focused orbit
// rings and trailing action planets. Shared scrolling and roving focus keep every
// Space reachable while the world's globe geometry remains independent.

import { AudioLines, Link2, Plus, RotateCcw } from "lucide-react";
import {
  useEffect,
  useLayoutEffect,
  useRef,
  useMemo,
  type CSSProperties,
} from "react";

import type { SwitcherSpaceItem } from "../../../../app/shell/switcherModel";
import { useSwitcherItem } from "../../../../app/shell/useSwitcherItem";
import { switcherSections, useSwitcherScroller } from "../../../../app/shell/useSwitcherScroller";
import { useSpaceIconUrl } from "../../../../features/scopedSpaces/spaceImages";
import { useI18n } from "../../../../i18n/I18nProvider";
import { FolderArtGlyph, folderTintStyle } from "../../../../features/dock/FolderArt";
import { useDecor, type SpaceSwitcherProps } from "../../../theme/decorSlots";
import { useAmbientLoop } from "../../../ui/motion/ambientPolicy";
import { HubHoverCard } from "../../../ui/overlay/HubHoverCard";
import { HubButton } from "../../../ui/primitive/HubButton";
import { HubTooltip } from "../../../ui/primitive/HubTooltip";
import { poseProperties, type BeaconPose } from "../geometry";
import { ORBIT_MS, sonarAnimation } from "../portal/curves";
import { useLens } from "./useLens";

const SKELETON_BEACONS = 5;
function formatCount(value: number): string {
  return value > 99 ? "99+" : String(value);
}

/** A beacon's pose as its inline style. */
function poseStyle(pose: BeaconPose): CSSProperties {
  return { ...poseProperties(pose), zIndex: pose.z } as CSSProperties;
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
}: {
  props: SpaceSwitcherProps;
  index: number;
  pose: BeaconPose;
}) {
  const base = useSwitcherItem(props, index);
  const Peek = useDecor("SpacePeek");
  const item = props.items[index];
  const unread = item.kind === "space" || item.kind === "group" ? item.unread : null;
  const sonar = useSonar(unread);
  const bindings = base;
  if (item.kind !== "space" && item.kind !== "group") return null;
  const name = item.kind === "space" ? item.name : item.label;
  const beacon = (
    <button type="button" {...anatomyProps("button", {
"data-scope": "switcher",
"data-part": "item",
"data-beacon": item.kind,
...(bindings)
})}>
      <span data-scope="switcher" data-part="thumb-frame" aria-hidden="true" className="hub-scope-switcher hub-part-thumb-frame">
      {item.kind === "space" ? (
        <SpaceLens item={item} />
      ) : (
        <span data-scope="horizon-beacon" data-part="lens" data-glyph="" className="hub-has-scope hub-scope-horizon-beacon hub-has-part hub-part-lens">
          <FolderArtGlyph accountId={props.accountId} folderId={item.folderId} size={22} spaces={item.children} />
        </span>
      )}
      <span ref={sonar} data-scope="horizon-beacon" data-part="sonar" aria-hidden="true" className="hub-has-scope hub-scope-horizon-beacon hub-has-part hub-part-sonar" />
      {unread !== null && unread > 0 && (
        <span data-scope="horizon-beacon" data-part="badge" aria-hidden="true" className="hub-has-scope hub-scope-horizon-beacon hub-has-part hub-part-badge">
          {formatCount(unread)}
        </span>
      )}
      </span>
      <span data-scope="horizon-beacon" data-part="label" aria-hidden="true" data-user-text="" className="hub-has-scope hub-scope-horizon-beacon hub-has-part hub-part-label">
        {/* The text is its own box, so a long name ends in an ellipsis while the label's pool
            (its ::before) keeps its soft edge (THEME2: no label runs into its neighbour's). */}
        <span data-scope="horizon-beacon" data-part="label-text" className="hub-has-scope hub-scope-horizon-beacon hub-has-part hub-part-label-text">
          {name}
        </span>
      </span>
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

    </li>
  );
}

/** Trailing outlined planets continue the dock; both remain keyboard reachable. */
function ActionPlanet({ props, index }: { props: SpaceSwitcherProps; index: number }) {
  const bindings = useSwitcherItem(props, index);
  const create = props.items[index].kind === "create";
  return <li data-scope="switcher" data-part="entry" data-kind={props.items[index].kind}
    data-index={index} data-arc-action=""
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
  const { items, currentId, orientation, status } = props;
  const { places, actions } = switcherSections(items);
  const contentKey = useMemo(() => ({ items, status }), [items, status]);
  useSwitcherScroller(list, { orientation, currentId, contentKey });
  useLayoutEffect(() => {
    const layout = list.current?.closest<HTMLElement>('[data-layout="horizon"]');
    const header = layout?.querySelector<HTMLElement>('header[data-region="banner"]');
    if (!layout || !header) return;
    const measure = () => layout.style.setProperty("--hub-layout-switcher-extent", `${header.offsetHeight}px`);
    const observer = new ResizeObserver(measure);
    observer.observe(header);
    measure();
    return () => observer.disconnect();
  }, []);
  return (
    <ul ref={list} data-scope="switcher" data-part="list" data-packed-dock="" data-scroller=""
      data-orientation={orientation} data-status={status}
      className="hub-has-scope hub-scope-switcher hub-has-part hub-part-list">
      {status === "loading" && Array.from({ length: SKELETON_BEACONS }, (_, index) => (
        <li key={index} data-scope="switcher" data-part="entry" data-kind="skeleton" aria-hidden="true"
          className="hub-scope-switcher hub-part-entry">
          <span data-scope="horizon-beacon" data-part="skeleton" className="hub-scope-horizon-beacon hub-part-skeleton" />
        </li>
      ))}
      {status === "error" && <li role="alert">
        {messages.scopedSpaces.errorMessage(props.errorCode ?? null)}
        <HubButton size="xs" variant="ghost" icon={<RotateCcw size={14} aria-hidden="true" />} onClick={props.onRetry}>
          {messages.shell.switcher.retry}
        </HubButton>
      </li>}
      {places.map(index => <BeaconEntry key={items[index].id} props={props} index={index}
        pose={{ x: 0, y: 0, size: 36, scale: 1, act: items[index].id === currentId ? 1 : 0,
          label: 1, opacity: 1, badge: 1, z: 1, reachable: true }} />)}
      {actions.map(index => <ActionPlanet key={items[index].id} props={props} index={index} />)}
    </ul>
  );
}
