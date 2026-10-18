import { anatomyProps } from "../../../ui/anatomy";
// Night Transit route bar (design-system 4.2 "Route bar"; the mockup's
// `nav.route`): every Space is a station on one line. A station is a pill
// with a porthole onto its place (graded, lite), the name in condensed caps,
// a sodium badge for attention and a light dot for unread; 16 x 2 px line
// segments between stations blend the neighbouring line colours, with a
// small train light crossing each in turn. The current station has a
// line-colour wash, a glowing porthole ring and a conic halo turning (the
// loops are decor, under the ambient policy, on visible stations only).
// Groups ride as stations with a folder glyph in the porthole; create and
// join are the dashed stations at the line's end, pinned after it.
//
// Badges sit in the station's flow as the mockup draws them; when one comes
// or goes the stations after it glide to their new place (FLIP, transform
// only).
//
// Behaviour is the host's: every item spreads `useSwitcherItem` on its one
// button. More stations than the bar holds scroll (owner 2026-09-29,
// useSwitcherScroller): the wheel runs the line sideways, its ends fade where
// it goes on, and the current station scrolls into view. Each Space's world
// bakes at idle, so a travel never waits for it.

import { Link2, Plus, RotateCcw } from "lucide-react";
import { useEffect, useLayoutEffect, useMemo, useRef, useSyncExternalStore, type CSSProperties, type RefObject } from "react";
import { useStore } from "zustand";

import type { SwitcherItem } from "../../../../app/shell/switcherModel";
import { useSwitcherItem } from "../../../../app/shell/useSwitcherItem";
import { switcherSections, useSwitcherScroller } from "../../../../app/shell/useSwitcherScroller";
import { SpaceImageLayer } from "../../../../features/scopedSpaces/SpaceImageLayer";
import { useI18n } from "../../../../i18n/I18nProvider";
import { FolderArtGlyph, folderTintStyle } from "../../../../features/dock/FolderArt";
import { appliedAppearanceStore } from "../../../theme/applyAppearance";
import { useDecor, type SpaceSwitcherProps } from "../../../theme/decorSlots";
import { titleTextLang } from "../../../theme/userTextLang";
import { ambientMode, registerAmbientLoop } from "../../../ui/motion/ambientPolicy";
import { HubHoverCard } from "../../../ui/overlay/HubHoverCard";
import { TEXTURE_BUDGET_BYTES, textures } from "../../../ui/portal/textureCache";
import { windowSizeStore } from "../../../ui/portal/worldBakeQueue";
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

/** The line colour an item rides on; `null` for the neutral line (groups, actions). */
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
    <i data-scope="night-route" data-part="seg" aria-hidden="true" style={style} className="hub-has-scope hub-scope-night-route hub-has-part hub-part-seg">
      <i data-scope="night-route" data-part="seg-train" className="hub-has-scope hub-scope-night-route hub-has-part hub-part-seg-train" />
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
        <button type="button" {...anatomyProps("button", {
"data-scope": "switcher",
"data-part": "item",
"style": lineStyle(lineOf(item)),
...(bindings)
})}>
          <span data-scope="switcher" data-part="thumb-frame" aria-hidden="true" className="hub-has-scope hub-scope-switcher hub-has-part hub-part-thumb-frame">
            <span data-scope="switcher" data-part="thumb" className="hub-has-scope hub-scope-switcher hub-has-part hub-part-thumb">
              <NightPlace place={item.place} use="port" lite />
              <SpaceImageLayer spaceId={item.spaceId} />
            </span>
            <i data-scope="night-route" data-part="halo" data-current={current ? "" : undefined} className="hub-has-scope hub-scope-night-route hub-has-part hub-part-halo" />
          </span>
          <span data-scope="switcher" data-part="label" data-truncate="" lang={titleTextLang(item.name)} className="hub-has-scope hub-scope-switcher hub-has-part hub-part-label">
            {item.name}
          </span>
          {badge === "dot" && <i data-scope="switcher" data-part="badge" data-kind="dot" aria-hidden="true" className="hub-has-scope hub-scope-switcher hub-has-part hub-part-badge" />}
          {badge !== "" && badge !== "dot" && (
            <span data-scope="switcher" data-part="badge" data-kind="attention" aria-hidden="true" className="hub-has-scope hub-scope-switcher hub-has-part hub-part-badge">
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
    case "group":
      return (
        <button
          type="button"
          {...anatomyProps("button", {
"data-scope": "switcher",
"data-part": "item",
"data-expanded": bindings["aria-expanded"] === true ? "" : undefined,
"data-folder": "",
"style": folderTintStyle(item.folderId),
...(bindings)
})}
        >
          <span data-scope="switcher" data-part="thumb-frame" aria-hidden="true" className="hub-has-scope hub-scope-switcher hub-has-part hub-part-thumb-frame">
            <span data-scope="switcher" data-part="thumb" data-glyph="" className="hub-has-scope hub-scope-switcher hub-has-part hub-part-thumb">
              <FolderArtGlyph accountId={props.accountId} folderId={item.folderId} size={15} spaces={item.children} />
            </span>
          </span>
          <span data-scope="switcher" data-part="label" data-truncate="" lang={titleTextLang(item.label)} className="hub-has-scope hub-scope-switcher hub-has-part hub-part-label">
            {item.label}
          </span>
          {item.unread !== null && item.unread > 0 && (
            <span data-scope="switcher" data-part="badge" data-kind="group" aria-hidden="true" className="hub-has-scope hub-scope-switcher hub-has-part hub-part-badge">
              {formatCount(item.unread)}
            </span>
          )}
        </button>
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
              <span data-scope="switcher" data-part="thumb" data-glyph="" className="hub-has-scope hub-scope-switcher hub-has-part hub-part-thumb">
                {item.kind === "create" ? <Plus size={15} /> : <Link2 size={15} />}
              </span>
            </span>
          </button>
        </HubTooltip>
      );
  }
}

/** A list's entries (the line's stations, or the pinned ones after it). */
const VISIBLE = ':scope > [data-part="entry"]';

/** Runs the halo and the segment trains of the stations under the ambient policy (decor loops). */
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

export function SpaceSwitcher(props: SpaceSwitcherProps) {
  const { messages } = useI18n();
  const list = useRef<HTMLUListElement>(null);
  const { items, currentId, orientation, status } = props;
  const reducedMotion = useStore(appliedAppearanceStore, (state) => state.effective.motion === "reduced");
  const dpr = useStore(appliedAppearanceStore, (state) => state.effective.dpr);
  const windowSize = useSyncExternalStore(windowSizeStore.subscribe, windowSizeStore.getSnapshot, windowSizeStore.getSnapshot);
  const positions = useRef(new Map<string, number>());
  const { places, actions } = switcherSections(items);
  const contentKey = useMemo(() => ({ items, status }), [items, status]);
  useSwitcherScroller(list, { orientation, currentId, contentKey });

  // A badge came, went or changed: the stations after it glide from where they were (FLIP).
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

  // The positions the next glide starts from follow every other change of layout.
  useLayoutEffect(() => {
    const element = list.current;
    if (element === null) return undefined;
    const record = () => {
      positions.current = entryPositions(element);
    };
    record();
    const observer = new ResizeObserver(record);
    observer.observe(element);
    for (const entry of element.children) observer.observe(entry);
    return () => observer.disconnect();
  }, [items, status]);

  useRouteLoops(list, `${currentId ?? ""}|${items.length}`);

  // The worlds of the Spaces bake at idle, one after another, one piece per idle callback.
  const spaces = items.filter((item) => item.kind === "space");
  const placesKey = spaces.map((item) => item.id).join("|");
  const placesRef = useRef(spaces);
  placesRef.current = spaces;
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

  const lastLine = places.length === 0 ? null : lineOf(items[places[places.length - 1]]);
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
              <HubSkeleton shape="control" width="short" />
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
        {places.map((index, position) => {
          const item = items[index];
          const previous = position === 0 ? null : items[places[position - 1]];
          return (
            <li key={item.id} data-scope="switcher" data-part="entry" data-kind={item.kind} data-index={index} className="hub-has-scope hub-scope-switcher hub-has-part hub-part-entry">
              {position === 0 ? null : <Segment from={lineOf(previous ?? undefined)} to={lineOf(item)} />}
              <Station props={props} index={index} />
            </li>
          );
        })}
      </ul>
      {actions.length > 0 && (
        <ul data-scope="switcher" data-part="actions" data-orientation={orientation} className="hub-has-scope hub-scope-switcher hub-has-part hub-part-actions">
          {actions.map((index, position) => (
            <li key={items[index].id} data-scope="switcher" data-part="entry" data-kind={items[index].kind} data-index={index} className="hub-has-scope hub-scope-switcher hub-has-part hub-part-entry">
              {/* The line runs on from its last station into the dashed ones at its end. */}
              {(position > 0 || places.length > 0) && <Segment from={position === 0 ? lastLine : null} to={null} />}
              <Station props={props} index={index} />
            </li>
          ))}
        </ul>
      )}
    </>
  );
}
