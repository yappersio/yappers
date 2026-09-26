// Relay's door column (design-system 4.6 "Door column"; the mockup's
// `nav.jump`): every Space is a door to a place. A door is an 80 x 124
// chamfered card: a header with the Space code (condensed 25) and its index,
// the place as a lime-on-black duotone (full colour when it is the place you
// are in; the colour scans in on hover), the name in condensed caps, a lime
// count when unread is known, and a green bar at the foot when this device
// is in the Space's voice. A 3 px lime marker slides to the current door, and
// to the target door while a jump runs (the door column stays live through
// the portal; the door you leave drops its current look at once). Inactive
// doors glitch once every 7 s, phase-shifted per Space (ambient). Under the
// doors, one dashed "+ JOIN" plate holds the create and join buttons; people,
// devices and groups ride as 24 px squares with their identicon or glyph
// (between the doors where they are docked, else under the plate, with
// "More").
//
// Behaviour is the host's: every item spreads `useSwitcherItem` on its one
// button, and overflow follows the contract (a whole prefix plus the current
// Space, then "More"; hidden items are inert). What fits is a pure model of
// the column's rows (`doorLayout.ts`) over the room the column has, so
// hiding an item never changes the next measurement. The foot's tag and
// barcode give way before a door does. The column's head, marker and foot
// are decoration (`aria-hidden`).

import { Folder, Laptop, MoreHorizontal, Plus, RotateCcw } from "lucide-react";
import { createRef, useEffect, useLayoutEffect, useMemo, useRef, type ReactNode, type RefObject } from "react";

import type { SwitcherItem, SwitcherSpaceItem } from "../../../../app/shell/switcherModel";
import { useSwitcherItem } from "../../../../app/shell/useSwitcherItem";
import { useI18n } from "../../../../i18n/I18nProvider";
import { useDecor, type SpaceSwitcherProps } from "../../../theme/decorSlots";
import { userTextLang } from "../../../theme/userTextLang";
import { fnv1a32 } from "../../../ui/art/seed";
import { usePlaceArt } from "../../../ui/art/usePlaceArt";
import { useAmbientLoop } from "../../../ui/motion/ambientPolicy";
import { HubHoverCard } from "../../../ui/overlay/HubHoverCard";
import { portalStore } from "../../../ui/portal/portalStore";
import { HubAvatar } from "../../../ui/primitive/HubAvatar";
import { HubButton } from "../../../ui/primitive/HubButton";
import { HubSkeleton } from "../../../ui/primitive/HubSkeleton";
import { HubTooltip } from "../../../ui/primitive/HubTooltip";
import { shortId } from "../../../format/shortId";
import { markedWord } from "../catalogParts";
import { doorIndex, doorIndexStore } from "../doorIndex";
import { DOOR_FLICKER_MS, DOOR_GLITCH_KEYS, DOOR_GLITCH_MS, EASE, MARKER_MS } from "../portal/curves";
import { DOOR_COLUMN, doorColumnOverflow, lastDoor, type DoorColumnEntry } from "./doorLayout";
import { Barcode } from "./Texture";

const SKELETON_ITEMS = 4;
/** The door art's CSS box (the thumbnail is drawn at least at 256 px). */
const DOOR_ART_PX = 88;

function formatCount(value: number): string {
  return value > 99 ? "99+" : String(value);
}

function sameIndices(a: ReadonlyMap<string, string>, b: ReadonlyMap<string, string>): boolean {
  if (a.size !== b.size) return false;
  for (const [key, value] of a) if (b.get(key) !== value) return false;
  return true;
}

/**
 * The door's glitch (ambient): stepped offsets once per cycle, phase-shifted
 * by the Space from the timeline's origin. It moves the whole duotone group
 * (its blend stays inside the group, so the move composites); the lime under
 * it shows as the concept's sliver at the edge. A door that is current or
 * hidden never glitches.
 */
function useDoorGlitch(ref: RefObject<HTMLElement | null>, spaceId: string, still: boolean) {
  useAmbientLoop("drift", ref, (element) => {
    if (still) return [];
    const animation = element.animate(
      DOOR_GLITCH_KEYS.map((key) => ({ offset: key.at, transform: key.transform, easing: "steps(1, end)" })),
      { duration: DOOR_GLITCH_MS, iterations: Infinity },
    );
    animation.startTime = -(fnv1a32(spaceId) % DOOR_GLITCH_MS);
    return [animation];
  });
}

function DoorArt({ item, still }: { item: SwitcherSpaceItem; still: boolean }) {
  const art = usePlaceArt({ place: item.place, kind: "thumb", size: DOOR_ART_PX });
  // A new ref when the door turns still or starts to glitch, so the ambient
  // loop is rebuilt (only doors that are neither current nor hidden glitch).
  const glitch = useMemo(() => createRef<HTMLSpanElement>(), [still]);
  useDoorGlitch(glitch, item.spaceId, still);
  const url = art.status === "url" ? art.url : null;
  const picture = url === null ? null : <img data-scope="relay-door" data-part="image" src={url} alt="" draggable={false} />;
  return (
    <span data-scope="relay-door" data-part="art" aria-hidden="true">
      <span ref={glitch} data-scope="relay-door" data-part="duo" data-glitch={still ? undefined : ""}>
        <span data-scope="relay-door" data-part="grey">
          {picture}
        </span>
      </span>
      <span data-scope="relay-door" data-part="colour">
        <span data-scope="relay-door" data-part="colour-inner">
          {picture}
        </span>
      </span>
    </span>
  );
}

function SpaceDoor({
  props,
  index,
  item,
  position,
  hidden,
}: {
  props: SpaceSwitcherProps;
  index: number;
  item: SwitcherSpaceItem;
  position: number;
  hidden: boolean;
}) {
  const bindings = useSwitcherItem(props, index);
  const Peek = useDecor("SpacePeek");
  const lang = userTextLang(item.name);
  const active = bindings["aria-current"] === "page";
  const door = (
    <button type="button" data-scope="switcher" data-part="item" data-door="space" {...bindings}>
      <span data-scope="relay-door" data-part="head" aria-hidden="true">
        <span data-scope="relay-door" data-part="plate" />
        <span data-scope="relay-door" data-part="code" lang={lang}>
          {item.code}
        </span>
        <span data-scope="relay-door" data-part="index">
          {doorIndex(position)}
        </span>
      </span>
      <DoorArt item={item} still={active || hidden} />
      <span data-scope="relay-door" data-part="name" aria-hidden="true" lang={lang}>
        {item.name}
      </span>
      {item.unread !== null && item.unread > 0 && (
        <span data-scope="relay-door" data-part="badge" aria-hidden="true">
          {formatCount(item.unread)}
        </span>
      )}
      {item.voiceLive === true && <span data-scope="relay-door" data-part="voice" aria-hidden="true" />}
    </button>
  );
  return (
    <HubHoverCard label={item.name} size="sm" content={<Peek item={item} anchor={null} />}>
      {door}
    </HubHoverCard>
  );
}

function CompactDoor({ props, index }: { props: SpaceSwitcherProps; index: number }) {
  const { messages } = useI18n();
  const bindings = useSwitcherItem(props, index);
  const item = props.items[index];
  let glyph: ReactNode = null;
  let label = "";
  let count: number | null = null;
  switch (item.kind) {
    case "person": {
      label = item.name ?? shortId(item.accountId);
      glyph = <HubAvatar seed={item.accountId} name={label} size="sm" />;
      break;
    }
    case "device":
      label = item.isLocal ? messages.shell.identity.thisDevice : shortId(item.deviceId);
      glyph = <Laptop size={14} aria-hidden="true" />;
      break;
    case "group":
      label = item.label;
      glyph = <Folder size={14} aria-hidden="true" />;
      count = item.children.length;
      break;
    default:
      return null;
  }
  return (
    <HubTooltip content={bindings["aria-label"]}>
      <button type="button" data-scope="switcher" data-part="item" data-door="compact" {...bindings}>
        <span data-scope="relay-door" data-part="glyph" aria-hidden="true">
          {glyph}
        </span>
        {count !== null && (
          <span data-scope="relay-door" data-part="count" aria-hidden="true">
            {formatCount(count)}
          </span>
        )}
      </button>
    </HubTooltip>
  );
}

/** One of the "+ JOIN" plate's two buttons: create shows the plus, join the word. */
function PlateButton({ props, index }: { props: SpaceSwitcherProps; index: number }) {
  const { messages } = useI18n();
  const bindings = useSwitcherItem(props, index);
  const create = props.items[index].kind === "create";
  return (
    <HubTooltip content={bindings["aria-label"]}>
      <button
        type="button"
        data-scope="switcher"
        data-part="item"
        data-door="action"
        data-action={create ? "create" : "join"}
        {...bindings}
      >
        {create ? (
          <Plus size={14} aria-hidden="true" />
        ) : (
          <span data-scope="relay-door" data-part="action-label" aria-hidden="true">
            {messages.experienceRelay.doors.join}
          </span>
        )}
      </button>
    </HubTooltip>
  );
}

function MoreDoor({ props }: { props: SpaceSwitcherProps }) {
  const bindings = props.moreProps();
  const count = props.hidden.size;
  const attention = [...props.hidden].some((index) => {
    const item = props.items[index];
    return item?.kind === "space" && item.unread !== null && item.unread > 0;
  });
  return (
    <HubTooltip content={bindings["aria-label"]}>
      <button type="button" data-scope="switcher" data-part="item" data-door="more" data-action="" {...bindings}>
        {count > 0 ? (
          <span data-scope="relay-door" data-part="action-label" aria-hidden="true">
            +{formatCount(count)}
          </span>
        ) : (
          <MoreHorizontal size={14} aria-hidden="true" />
        )}
        {attention && <span data-scope="relay-door" data-part="dot" aria-hidden="true" />}
      </button>
    </HubTooltip>
  );
}

function isAction(item: SwitcherItem): boolean {
  return item.kind === "create" || item.kind === "join";
}

/**
 * Each shown door's offset from the marker's container, by item id. Read
 * where layout is fresh anyway (after React commits the column), so a jump
 * never has to measure: the marker moves from these.
 */
function doorOffsets(list: HTMLElement, container: Element | null): Map<string, number> {
  const offsets = new Map<string, number>();
  for (const entry of list.querySelectorAll<HTMLElement>(':scope > [data-part="entry"][data-door-entry]')) {
    const door = entry.querySelector<HTMLElement>('[data-door="space"]');
    const key = door?.dataset.switcherItem;
    if (key === undefined || entry.dataset.overflow !== undefined) continue;
    let top = 0;
    for (let node: HTMLElement | null = entry; node !== null && node !== container; node = node.offsetParent as HTMLElement | null) {
      top += node.offsetTop;
    }
    offsets.set(key, top);
  }
  return offsets;
}

/** The door marker: slides (snap easing) to the door of `key`, or hides when none shows. */
function placeMarker(marker: HTMLElement, offsets: ReadonlyMap<string, number>, key: string | null, animate: boolean): void {
  const offset = key === null ? undefined : offsets.get(key);
  if (offset === undefined) {
    marker.dataset.state = "hidden";
    return;
  }
  const next = `translateY(${offset}px)`;
  const previous = marker.style.transform;
  marker.style.transform = next;
  const wasHidden = marker.dataset.state === "hidden";
  marker.dataset.state = "shown";
  if (!animate || wasHidden || previous === "" || previous === next) return;
  if (document.documentElement.dataset.hubMotion === "reduced") return;
  marker.animate([{ transform: previous }, { transform: next }], { duration: MARKER_MS, easing: EASE.snap });
}

/** The Space a running jump travels to (`space:<id>`), else null. */
function jumpTarget(): string | null {
  const state = portalStore.getState();
  const running = state.phase === "cover" || state.phase === "hold";
  return running && state.kind !== "peer" && state.arrivalKey?.startsWith("space:") === true ? state.arrivalKey : null;
}

interface Entity {
  item: SwitcherItem;
  index: number;
}

function EntityEntry({ props, entity, position }: { props: SpaceSwitcherProps; entity: Entity; position: number }) {
  const { item, index } = entity;
  const hidden = props.hidden.has(index);
  return (
    <li
      data-scope="switcher"
      data-part="entry"
      data-kind={item.kind}
      data-index={index}
      data-door-entry={item.kind === "space" ? "" : undefined}
      data-row={item.kind === "space" ? undefined : ""}
      data-overflow={hidden ? "" : undefined}
      inert={hidden || undefined}
    >
      {item.kind === "space" ? (
        <SpaceDoor props={props} index={index} item={item} position={position} hidden={hidden} />
      ) : (
        <CompactDoor props={props} index={index} />
      )}
    </li>
  );
}

export function SpaceSwitcher(props: SpaceSwitcherProps) {
  const { messages } = useI18n();
  const text = messages.experienceRelay.doors;
  const tag = markedWord(text.tag);
  const column = useRef<HTMLDivElement>(null);
  const list = useRef<HTMLUListElement>(null);
  const marker = useRef<HTMLSpanElement>(null);
  const { items, currentId, status, hidden } = props;
  const spaces = items.filter((item): item is SwitcherSpaceItem => item.kind === "space");
  const entities: Entity[] = items.map((item, index) => ({ item, index })).filter(({ item }) => !isAction(item));
  const actions = items.map((item, index) => ({ item, index })).filter(({ item }) => isAction(item));
  const kinds = entities.map(({ item }): DoorColumnEntry => (item.kind === "space" ? "door" : "square"));
  const split = lastDoor(kinds);
  const leading = entities.slice(0, split + 1);
  const trailing = entities.slice(split + 1);

  // Door indices, published for the place card and the portal HUD.
  const positions = new Map<string, number>();
  spaces.forEach((item, position) => positions.set(item.id, position + 1));
  useEffect(() => {
    const indices = new Map<string, string>();
    for (const item of spaces) indices.set(item.spaceId, doorIndex(positions.get(item.id) ?? 0));
    const current = spaces.find((item) => item.id === currentId)?.spaceId ?? null;
    const state = doorIndexStore.getState();
    if (!sameIndices(indices, state.indices) || current !== state.current) doorIndexStore.setState({ indices, current });
  });

  // What fits, from the room alone: the column's height less its head and
  // foot. The foot's tag and barcode give way first (`data-compact`).
  const layout = useRef({ kinds, entities, currentId, plate: actions.length > 0, onOverflow: props.onOverflow });
  layout.current = { kinds, entities, currentId, plate: actions.length > 0, onOverflow: props.onOverflow };
  useLayoutEffect(() => {
    const root = column.current;
    if (root === null) return undefined;
    const extra = root.querySelector<HTMLElement>('[data-part="foot-extra-inner"]');
    const measure = () => {
      const current = layout.current;
      const head = root.querySelector<HTMLElement>(':scope > [data-part="head"]');
      const hazard = root.querySelector<HTMLElement>('[data-part="foot"] > [data-part="hazard"]');
      // The list starts one gap above its first row (every row carries its gap).
      const room = root.clientHeight - (head?.offsetHeight ?? 0) - (hazard?.offsetHeight ?? 0) + DOOR_COLUMN.gap;
      const currentEntry = current.entities.findIndex(({ item }) => item.id === current.currentId);
      const full = doorColumnOverflow(current.kinds, currentEntry, room - (extra?.offsetHeight ?? 0), current.plate);
      const compact = full.length > 0;
      if (compact) root.dataset.compact = "";
      else delete root.dataset.compact;
      const hide = compact ? doorColumnOverflow(current.kinds, currentEntry, room, current.plate) : full;
      current.onOverflow(hide.map((position) => current.entities[position].index));
    };
    measure();
    const observer = new ResizeObserver(measure);
    observer.observe(root);
    if (extra !== null) observer.observe(extra);
    return () => observer.disconnect();
  }, [items, currentId, status]);

  // The marker follows the current door, and the target door while a jump
  // runs; the door being left drops its current look at once (`data-jumping`
  // on the list). A jump only writes: the offsets come from the last layout.
  const offsets = useRef<ReadonlyMap<string, number>>(new Map());
  useLayoutEffect(() => {
    const element = list.current;
    const bar = marker.current;
    if (element === null || bar === null) return undefined;
    let jumping: string | null = null;
    const sync = (animate: boolean) => {
      const target = jumpTarget();
      if (target !== jumping) {
        for (const door of element.querySelectorAll<HTMLElement>('[data-door="space"][data-jumping]')) {
          delete door.dataset.jumping;
        }
        jumping = target;
        if (target === null) delete element.dataset.jumping;
        else element.dataset.jumping = "";
        const door =
          target === null
            ? null
            : element.querySelector<HTMLElement>(`[data-door="space"][data-switcher-item="${CSS.escape(target)}"]`);
        if (door !== null) {
          door.dataset.jumping = "";
          const plate = door.querySelector<HTMLElement>('[data-part="plate"]');
          if (plate !== null && document.documentElement.dataset.hubMotion !== "reduced") {
            // `door-flick`: the lime header fades off twice.
            plate.animate(
              [
                { offset: 0, opacity: 1 },
                { offset: 0.25, opacity: 0 },
                { offset: 0.5, opacity: 1 },
                { offset: 0.75, opacity: 0 },
                { offset: 1, opacity: 1 },
              ],
              { duration: DOOR_FLICKER_MS },
            );
          }
        }
      }
      placeMarker(bar, offsets.current, jumping ?? layout.current.currentId, animate);
    };
    sync(false);
    const unsubscribe = portalStore.subscribe((state, previous) => {
      if (state.phase !== previous.phase || state.arrivalKey !== previous.arrivalKey) sync(true);
    });
    return unsubscribe;
  }, []);
  useLayoutEffect(() => {
    const element = list.current;
    const bar = marker.current;
    if (element === null || bar === null) return;
    offsets.current = doorOffsets(element, bar.offsetParent);
    placeMarker(bar, offsets.current, jumpTarget() ?? currentId, true);
  }, [currentId, hidden, items]);

  const entry = (entity: Entity) => (
    <EntityEntry key={entity.item.id} props={props} entity={entity} position={positions.get(entity.item.id) ?? 0} />
  );
  return (
    <div ref={column} data-scope="relay-doors" data-part="column">
      <div data-scope="relay-doors" data-part="head" aria-hidden="true">
        <span>{text.head}</span>
        <b>{doorIndex(spaces.length)}</b>
      </div>
      <div data-scope="relay-doors" data-part="doors">
        <span ref={marker} data-scope="relay-doors" data-part="marker" data-state="hidden" aria-hidden="true" />
        <ul ref={list} data-scope="switcher" data-part="list" data-orientation="vertical" data-status={status}>
          {status === "loading" &&
            Array.from({ length: SKELETON_ITEMS }, (_, index) => (
              <li key={`skeleton-${index}`} data-scope="switcher" data-part="entry" data-kind="skeleton" aria-hidden="true">
                <HubSkeleton shape="rect" />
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
          {leading.map(entry)}
          {actions.length > 0 && (
            <li data-scope="switcher" data-part="entry" data-kind="actions">
              {actions.map(({ item, index }) => (
                <PlateButton key={item.id} props={props} index={index} />
              ))}
            </li>
          )}
          {trailing.map(entry)}
          <li
            data-scope="switcher"
            data-part="entry"
            data-kind="more"
            data-row=""
            data-overflow={hidden.size === 0 ? "" : undefined}
            inert={hidden.size === 0 || undefined}
          >
            <MoreDoor props={props} />
          </li>
        </ul>
      </div>
      <div data-scope="relay-doors" data-part="foot" aria-hidden="true">
        <div data-scope="relay-doors" data-part="foot-extra">
          <div data-scope="relay-doors" data-part="foot-extra-inner">
            <span data-scope="relay-doors" data-part="tag">
              {tag[0]}
              <b>{tag[1]}</b>
              {tag[2]}
            </span>
            <Barcode seed={`relay-doors:${props.accountId}`} width={58} height={16} />
            {/* The concept's build line: the app knows no build number yet, so its room stays empty. */}
            <span data-scope="relay-doors" data-part="build" />
          </div>
        </div>
        <span data-scope="relay-doors" data-part="hazard" />
      </div>
    </div>
  );
}
