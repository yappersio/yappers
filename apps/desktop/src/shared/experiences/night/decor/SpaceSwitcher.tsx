// Night Transit route bar (design-system 4.2 "Route bar"; the mockup's
// `nav.route`): every Space is a station on one line. A station is a pill
// with a porthole onto its place (graded, lite), the name in condensed caps,
// a sodium badge for attention and a light dot for unread; 16 x 2 px line
// segments between stations blend the neighbouring line colours, with a
// small train light crossing each in turn. The current station has a
// line-colour wash, a glowing porthole ring and a conic halo turning (the
// loops are decor, under the ambient policy, on visible stations only).
// People and devices ride as stations with their avatar or glyph in the
// porthole; create, join and More are the dashed stations at the line's end.
//
// Badges sit in the station's flow as the mockup draws them; when one comes
// or goes the stations after it glide to their new place (FLIP, transform
// only). Overflow is measured as if every station kept its badge room, so a
// badge never moves a station into or out of More.
//
// Behaviour is the host's: every item spreads `useSwitcherItem` on its one
// button, and overflow follows the contract (a whole prefix plus the current
// Space, then a "More" station; hidden items are out of flow and inert).
// Each visible Space's world bakes at idle, so a travel never waits for it.

import { Folder, Laptop, Link2, MoreHorizontal, Plus, RotateCcw } from "lucide-react";
import { useEffect, useLayoutEffect, useRef, useSyncExternalStore, type CSSProperties, type RefObject } from "react";
import { useStore } from "zustand";

import { overflowingItems } from "../../../../app/shell/decor-defaults/SpaceSwitcher";
import type { SwitcherItem } from "../../../../app/shell/switcherModel";
import { useSwitcherItem } from "../../../../app/shell/useSwitcherItem";
import { useI18n } from "../../../../i18n/I18nProvider";
import { shortId } from "../../../format/shortId";
import { appliedAppearanceStore } from "../../../theme/applyAppearance";
import { useDecor, type SpaceSwitcherProps } from "../../../theme/decorSlots";
import { userTextLang } from "../../../theme/userTextLang";
import { ambientMode, registerAmbientLoop } from "../../../ui/motion/ambientPolicy";
import { HubHoverCard } from "../../../ui/overlay/HubHoverCard";
import { TEXTURE_BUDGET_BYTES, textures } from "../../../ui/portal/textureCache";
import { windowSizeStore } from "../../../ui/portal/worldBakeQueue";
import { HubAvatar } from "../../../ui/primitive/HubAvatar";
import { HubButton } from "../../../ui/primitive/HubButton";
import { HubSkeleton } from "../../../ui/primitive/HubSkeleton";
import { HubTooltip } from "../../../ui/primitive/HubTooltip";
import { lineColor } from "../palettes";
import { haloAnimation, requestPlace, segTrainAnimation, shiftAnimation } from "../portal/layers";
import { NightPlace, worldRequest } from "./WorldBackdrop";

const SKELETON_ITEMS = 4;

function formatCount(value: number): string {
  return value > 99 ? "99+" : String(value);
}

/** The line colour an item rides on; `null` for the neutral line (people, devices, groups, actions). */
function lineOf(item: SwitcherItem | undefined): string | null {
  return item?.kind === "space" ? lineColor(item.spaceId, item.place) : null;
}

function lineStyle(line: string | null): CSSProperties | undefined {
  return line === null ? undefined : ({ "--night-line": line } as CSSProperties);
}

/** What a Space station's badge shows: an attention count, an unread dot, or nothing. */
function badgeOf(item: SwitcherItem): string {
  if (item.kind !== "space") return "";
  if (item.attention !== null && item.attention > 0) return formatCount(item.attention);
  return item.unread !== null && item.unread > 0 ? "dot" : "";
}

/** The segment before a station: from the previous visible station's line to this one's. */
function Segment({ from, to }: { from: string | null; to: string | null }) {
  const style = {
    ...(from === null ? {} : { "--night-seg-a": from }),
    ...(to === null ? {} : { "--night-seg-b": to }),
  } as CSSProperties;
  return (
    <i data-scope="night-route" data-part="seg" aria-hidden="true" style={style}>
      <i data-scope="night-route" data-part="seg-train" />
    </i>
  );
}

function Station({ props, index }: { props: SpaceSwitcherProps; index: number }) {
  const { messages } = useI18n();
  const bindings = useSwitcherItem(props, index);
  const Peek = useDecor("SpacePeek");
  const item = props.items[index];
  const current = bindings["data-current"] !== undefined;

  switch (item.kind) {
    case "space": {
      const badge = badgeOf(item);
      const button = (
        <button type="button" data-scope="switcher" data-part="item" style={lineStyle(lineOf(item))} {...bindings}>
          <span data-scope="switcher" data-part="thumb-frame" aria-hidden="true">
            <span data-scope="switcher" data-part="thumb">
              <NightPlace place={item.place} use="port" lite />
            </span>
            <i data-scope="night-route" data-part="halo" data-current={current ? "" : undefined} />
          </span>
          <span data-scope="switcher" data-part="label" data-truncate="" lang={userTextLang(item.name)}>
            {item.name}
          </span>
          {badge === "dot" && <i data-scope="switcher" data-part="badge" data-kind="dot" aria-hidden="true" />}
          {badge !== "" && badge !== "dot" && (
            <span data-scope="switcher" data-part="badge" data-kind="attention" aria-hidden="true">
              {badge}
            </span>
          )}
        </button>
      );
      return (
        <HubHoverCard label={item.name} size="sm" content={<Peek item={item} anchor={null} />}>
          {button}
        </HubHoverCard>
      );
    }
    case "person": {
      const name = item.name ?? shortId(item.accountId);
      return (
        <button type="button" data-scope="switcher" data-part="item" {...bindings}>
          <span data-scope="switcher" data-part="thumb-frame" aria-hidden="true">
            <span data-scope="switcher" data-part="thumb">
              <HubAvatar seed={item.accountId} name={name} size="sm" standalone={false} />
            </span>
          </span>
          <span data-scope="switcher" data-part="label" data-truncate="" lang={userTextLang(name)}>
            {name}
          </span>
        </button>
      );
    }
    case "device":
      return (
        <button type="button" data-scope="switcher" data-part="item" {...bindings}>
          <span data-scope="switcher" data-part="thumb-frame" aria-hidden="true">
            <span data-scope="switcher" data-part="thumb" data-glyph="">
              <Laptop size={15} />
            </span>
          </span>
          <span data-scope="switcher" data-part="label" data-truncate="">
            {item.isLocal ? messages.shell.identity.thisDevice : shortId(item.deviceId)}
          </span>
        </button>
      );
    case "group":
      return (
        <button
          type="button"
          data-scope="switcher"
          data-part="item"
          data-expanded={bindings["aria-expanded"] === true ? "" : undefined}
          {...bindings}
        >
          <span data-scope="switcher" data-part="thumb-frame" aria-hidden="true">
            <span data-scope="switcher" data-part="thumb" data-glyph="">
              <Folder size={15} />
            </span>
          </span>
          <span data-scope="switcher" data-part="label" data-truncate="" lang={userTextLang(item.label)}>
            {item.label}
          </span>
          <span data-scope="switcher" data-part="badge" data-kind="group" aria-hidden="true">
            {formatCount(item.children.length)}
          </span>
        </button>
      );
    case "create":
    case "join":
      return (
        <HubTooltip content={bindings["aria-label"]}>
          <button type="button" data-scope="switcher" data-part="item" data-action="" {...bindings}>
            <span data-scope="switcher" data-part="thumb-frame" aria-hidden="true">
              <span data-scope="switcher" data-part="thumb" data-glyph="">
                {item.kind === "create" ? <Plus size={15} /> : <Link2 size={15} />}
              </span>
            </span>
          </button>
        </HubTooltip>
      );
  }
}

function MoreStation({ props }: { props: SpaceSwitcherProps }) {
  const bindings = props.moreProps();
  const count = props.hidden.size;
  const attention = [...props.hidden].some((index) => {
    const item = props.items[index];
    return item?.kind === "space" && item.unread !== null && item.unread > 0;
  });
  return (
    <HubTooltip content={bindings["aria-label"]}>
      <button
        type="button"
        data-scope="switcher"
        data-part="item"
        data-action=""
        data-more=""
        data-expanded={bindings["aria-expanded"] ? "" : undefined}
        {...bindings}
      >
        <span data-scope="switcher" data-part="thumb-frame" aria-hidden="true">
          <span data-scope="switcher" data-part="thumb" data-glyph="">
            {count > 0 ? (
              <span data-scope="switcher" data-part="code">
                +{formatCount(count)}
              </span>
            ) : (
              <MoreHorizontal size={15} />
            )}
          </span>
        </span>
        {attention && <i data-scope="switcher" data-part="badge" data-kind="dot" aria-hidden="true" />}
      </button>
    </HubTooltip>
  );
}

/** Visible entries only: a hidden entry is out of flow and never animates. */
const VISIBLE = ':scope > [data-part="entry"]:not([data-overflow])';

/** Runs the halo and the segment trains of the visible stations under the ambient policy (decor loops). */
function useRouteLoops(list: RefObject<HTMLUListElement | null>, signature: string): void {
  const ambient = useStore(appliedAppearanceStore, (state) => state.effective.ambient);
  const reducedMotion = useStore(appliedAppearanceStore, (state) => state.effective.motion === "reduced");
  const mode = ambientMode("decor", { ambient, reducedMotion });
  useLayoutEffect(() => {
    const element = list.current;
    if (element === null || mode !== "run") return undefined;
    const animations: Animation[] = [];
    element
      .querySelectorAll(`${VISIBLE} [data-scope="night-route"][data-part="halo"][data-current]`)
      .forEach((halo) => animations.push(haloAnimation(halo)));
    element.querySelectorAll(`${VISIBLE} [data-scope="night-route"][data-part="seg-train"]`).forEach((train, index) => {
      animations.push(segTrainAnimation(train, index + 1));
    });
    const unregister = registerAmbientLoop({
      setPaused(paused) {
        for (const animation of animations) {
          if (paused) animation.pause();
          else animation.play();
        }
      },
    });
    return () => {
      unregister();
      for (const animation of animations) animation.cancel();
    };
  }, [list, mode, signature]);
}

/** Each visible entry's left edge, by its item index (layout positions: transforms do not move them). */
function entryPositions(list: HTMLElement): Map<string, number> {
  const positions = new Map<string, number>();
  for (const entry of list.querySelectorAll<HTMLElement>(`${VISIBLE}[data-index]`)) {
    positions.set(entry.dataset.index ?? "", entry.offsetLeft);
  }
  return positions;
}

/**
 * The width an entry is measured at for overflow: a Space station away from
 * the current one always keeps its badge room, whether a badge shows or not.
 */
function measuredWidth(entry: HTMLElement, room: number): number {
  const item = entry.querySelector<HTMLElement>('[data-scope="switcher"][data-part="item"]');
  if (entry.dataset.kind !== "space" || item === null || item.dataset.current !== undefined) return entry.offsetWidth;
  const gap = Number.parseFloat(getComputedStyle(item).columnGap) || 0;
  const badges = [...item.querySelectorAll<HTMLElement>(':scope > [data-part="badge"]')].reduce(
    (sum, badge) => sum + badge.offsetWidth + gap,
    0,
  );
  return entry.offsetWidth - badges + Math.max(badges, room + gap);
}

export function SpaceSwitcher(props: SpaceSwitcherProps) {
  const { messages } = useI18n();
  const list = useRef<HTMLUListElement>(null);
  const { items, currentId, orientation, status, hidden, onOverflow } = props;
  const currentIndex = currentId === null ? -1 : items.findIndex((item) => item.id === currentId);
  const reducedMotion = useStore(appliedAppearanceStore, (state) => state.effective.motion === "reduced");
  const dpr = useStore(appliedAppearanceStore, (state) => state.effective.dpr);
  const windowSize = useSyncExternalStore(windowSizeStore.subscribe, windowSizeStore.getSnapshot, windowSizeStore.getSnapshot);
  const positions = useRef(new Map<string, number>());

  // A badge came, went or changed: the stations after it glide from where they were (FLIP).
  // Declared before the measure below, which records the new positions in the same commit.
  const badges = items.map(badgeOf).join("|");
  useLayoutEffect(() => {
    const element = list.current;
    if (element === null) return;
    const before = positions.current;
    const after = entryPositions(element);
    positions.current = after;
    if (reducedMotion) return;
    for (const [index, left] of after) {
      const was = before.get(index);
      const entry = element.querySelector<HTMLElement>(`${VISIBLE}[data-index="${index}"]`);
      if (was !== undefined && entry !== null && Math.abs(was - left) >= 0.5) shiftAnimation(entry, was - left);
    }
  }, [badges, reducedMotion]);

  // Measure what fits (observed, never per frame), as the default switcher does.
  const layout = useRef({ currentIndex, onOverflow });
  layout.current = { currentIndex, onOverflow };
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
      const room = Number.parseFloat(style.getPropertyValue("--night-badge-size")) || 0;
      const padding = Number.parseFloat(style.paddingLeft) + Number.parseFloat(style.paddingRight);
      const taken = fixed.reduce((sum, entry) => sum + entry.offsetWidth + gap, 0);
      const available = element.clientWidth - padding - taken;
      const more = element.querySelector<HTMLElement>(':scope > [data-part="entry"][data-kind="more"]');
      const widths = entries.map((entry) => measuredWidth(entry, room));
      report(overflowingItems(widths, gap, available, (more?.offsetWidth ?? 0) + gap, current));
      positions.current = entryPositions(element);
    };
    measure();
    const observer = new ResizeObserver(measure);
    observer.observe(element);
    for (const entry of element.children) observer.observe(entry);
    return () => observer.disconnect();
  }, [items, currentIndex, status]);

  useRouteLoops(list, `${currentId ?? ""}|${items.length}|${[...hidden].join(",")}`);

  // The worlds of the visible Spaces bake at idle, one after another, one piece per idle callback.
  const places = items.filter((item, index) => item.kind === "space" && !hidden.has(index));
  const placesKey = places.map((item) => item.id).join("|");
  const placesRef = useRef(places);
  placesRef.current = places;
  useEffect(() => {
    let current = true;
    void (async () => {
      for (const item of placesRef.current) {
        // The cache keeps half its budget free for what shows and the portal's pieces.
        if (!current || textures.bytes() > TEXTURE_BUDGET_BYTES / 2) return;
        if (item.kind === "space") await requestPlace(worldRequest(item.place, dpr));
      }
    })();
    return () => {
      current = false;
    };
  }, [dpr, placesKey, windowSize]);

  let previousLine: string | null = null;
  const entries = items.map((item, index) => {
    const line = lineOf(item);
    const out = hidden.has(index);
    const segment = index === 0 ? null : <Segment from={previousLine} to={line} />;
    if (!out) previousLine = line;
    return (
      <li
        key={item.id}
        data-scope="switcher"
        data-part="entry"
        data-kind={item.kind}
        data-index={index}
        data-overflow={out ? "" : undefined}
        inert={out || undefined}
      >
        {segment}
        <Station props={props} index={index} />
      </li>
    );
  });
  return (
    <ul ref={list} data-scope="switcher" data-part="list" data-orientation={orientation} data-status={status}>
      {status === "loading" &&
        Array.from({ length: SKELETON_ITEMS }, (_, index) => (
          <li key={`skeleton-${index}`} data-scope="switcher" data-part="entry" data-kind="skeleton" aria-hidden="true">
            <HubSkeleton shape="control" width="short" />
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
      {entries}
      <li
        data-scope="switcher"
        data-part="entry"
        data-kind="more"
        data-overflow={hidden.size === 0 ? "" : undefined}
        inert={hidden.size === 0 || undefined}
      >
        {items.length > 0 && <Segment from={previousLine} to={null} />}
        <MoreStation props={props} />
      </li>
    </ul>
  );
}
