// Open Sky's places row (design-system 4.1 "Places row", 9.5; the mockup's
// `.places`): every Space is a round window onto its own place, in the sky
// bar. A dotted flight line runs behind the windows. The window you are in
// is 42 px with a halo and a white "you are here" pip; the others are 36 px
// boxes whose 42 px window is drawn at scale(.857), so a change of place
// morphs the window instead of resizing its picture, and the windows it
// moves glide to their new places on the spring (FLIP). A Space with mentions
// carries a terra count, one with unread messages a white dot, one that is
// refreshing a dashed ring turning around it; live voice is a green dot.
// People, devices and groups are round windows too; `+` creates, the link
// window joins, "+N" opens the hidden ones.
//
// Behaviour is the host's: every item spreads `useSwitcherItem` on its one
// focusable element (roving focus, keys, activation, prepare on hover, the
// context menu). Only whole items show: the row measures what fits between
// the home window and the search pill (its own width plus the sky bar's
// flexible gap and status cell, which never changes as items hide), keeps a
// prefix and the current Space, and reports the rest.

import { Folder, Laptop, Link2, Plus, RotateCcw } from "lucide-react";
import { useEffect, useLayoutEffect, useRef, useState } from "react";
import { useStore } from "zustand";

import { useI18n } from "../../../../i18n/I18nProvider";
import { overflowingItems } from "../../../../app/shell/decor-defaults/SpaceSwitcher";
import { useSwitcherItem } from "../../../../app/shell/useSwitcherItem";
import { appliedAppearanceStore } from "../../../theme/applyAppearance";
import { useDecor, type SpaceSwitcherProps } from "../../../theme/decorSlots";
import { userTextLang } from "../../../theme/userTextLang";
import type { PlaceRef } from "../../../../state/appearance/spaceArtStore";
import { pictureKey } from "../../../ui/art/artCache";
import { decodeImage, svgUrl } from "../../../ui/art/artRaster";
import { ARTWORK_SIZE, ARTWORK_SOURCE, type ArtworkId } from "../../../ui/art/artworks";
import { derivePlace, placeKey } from "../../../ui/art/placeModel";
import { pictureUrls } from "../../../ui/art/useAvatarArt";
import { useAmbientLoop } from "../../../ui/motion/ambientPolicy";
import { portalStore } from "../../../ui/portal/portalStore";
import { HubHoverCard } from "../../../ui/overlay/HubHoverCard";
import { HubAvatar } from "../../../ui/primitive/HubAvatar";
import { HubButton } from "../../../ui/primitive/HubButton";
import { HubSkeleton } from "../../../ui/primitive/HubSkeleton";
import { HubTooltip } from "../../../ui/primitive/HubTooltip";
import { shortId } from "../../../format/shortId";
import { SCENE_H, SCENE_W, placeFraming, renderPlaceRegion, type Framing } from "../art/renderPlace";
import { followLayer, gradeCanvasDusk, spinAnimation, viewPanAnimation } from "../portal/layers";

const SKELETON_ITEMS = 4;
/** How much wider the current window's box is than the others' (42 against 36 px). */
const CURRENT_GROWTH = 6;

function formatCount(value: number): string {
  return value > 99 ? "99+" : String(value);
}

// ---------------------------------------------------------------------------
// A place seen through a window (the mockup's `viewHtml` and `cropCss`).

export type PlaceFraming = "window" | "peek" | "start";

/**
 * The artworks' framing in each kind of window (the mockup's `PLACES[...].win`
 * and `.peek`, point u, v at zoom z; the channel start's window is the place
 * window at 0.6 of its zoom, `.empty__win`).
 */
export const ARTWORK_FRAMING: Readonly<Record<ArtworkId, Record<PlaceFraming, Framing>>> = {
  tokyo: { window: [0.655, 0.29, 6.2], peek: [0.62, 0.34, 1.35], start: [0.655, 0.29, 3.72] },
  istanbul: { window: [0.585, 0.5, 5.6], peek: [0.58, 0.46, 1.4], start: [0.585, 0.5, 3.36] },
};

const ARTWORK_ASPECT = ARTWORK_SIZE.h / ARTWORK_SIZE.w;
/** A generated scene's aspect (the mockup's `ar: 900 / 1600`). */
const SCENE_ASPECT = SCENE_H / SCENE_W;

/** The two artworks, decoded once per session for cropping (never painted whole into a small box). */
const decodedArtworks = new Map<ArtworkId, Promise<HTMLImageElement>>();
/** Window crops by artwork, framing, box and pixel ratio: a handful per session. */
const artworkCrops = new Map<string, Promise<ImageBitmap>>();

/**
 * The part of an artwork a window shows, as a bitmap at the window's device
 * size: the mockup's framing (`viewHtml`, `cropCss`) cut straight from the
 * decoded artwork, `pad` CSS px wider and 2 px taller so the view can pan.
 */
function artworkCrop(id: ArtworkId, framing: PlaceFraming, w: number, h: number, pad: number, dpr: number): Promise<ImageBitmap> {
  const key = `${id}|${framing}|${w}x${h}+${pad}@${dpr}`;
  let crop = artworkCrops.get(key);
  if (crop === undefined) {
    let image = decodedArtworks.get(id);
    if (image === undefined) {
      image = decodeImage(ARTWORK_SOURCE[id]);
      decodedArtworks.set(id, image);
      image.catch(() => decodedArtworks.delete(id));
    }
    const view = framedView(w, h, ARTWORK_FRAMING[id][framing], pad, ARTWORK_ASPECT);
    const scale = ARTWORK_SIZE.w / view.width;
    const width = w + pad;
    const height = h + (pad === 0 ? 0 : 2);
    crop = image.then((decoded) =>
      createImageBitmap(decoded, -view.left * scale, -view.top * scale, width * scale, height * scale, {
        resizeWidth: Math.max(1, Math.round(width * dpr)),
        resizeHeight: Math.max(1, Math.round(height * dpr)),
        resizeQuality: "high",
      }),
    );
    artworkCrops.set(key, crop);
    crop.catch(() => artworkCrops.delete(key));
  }
  return crop;
}

function clampRange(value: number, min: number, max: number): number {
  return Math.min(max, Math.max(min, value));
}

/**
 * The view's box inside a `w` x `h` window framing point (u, v) of a picture
 * of `aspect` at zoom z (`viewHtml`; `margin` leaves room to pan).
 */
function framedView(
  w: number,
  h: number,
  framing: Framing,
  margin: number,
  aspect: number,
): { left: number; top: number; width: number; height: number } {
  const [u, v, z] = framing;
  const width = w * z;
  const height = width * aspect;
  return {
    left: clampRange(w / 2 - u * width, w - width + margin, 0),
    top: clampRange(h / 2 - v * height, h - height + (margin === 0 ? 0 : 2), 0),
    width,
    height,
  };
}

const round1 = (value: number) => Math.round(value * 10) / 10;

export interface PlaceViewProps {
  place: PlaceRef;
  /** The window's CSS box. */
  w: number;
  h: number;
  /** `window`: the places row's close-up (pans); `peek`: the wider hover-card view; `start`: the channel start. */
  framing: PlaceFraming;
  /** Pans the view (ambient `drift`, the mockup's 24 s `view-pan`). */
  pan?: boolean;
}

/** An artwork through a window, cropped like the mockup. */
function ArtworkView({ id, w, h, framing, pan }: { id: ArtworkId; w: number; h: number; framing: PlaceFraming; pan: boolean }) {
  const layer = useRef<HTMLSpanElement>(null);
  const canvas = useRef<HTMLCanvasElement>(null);
  const dpr = useStore(appliedAppearanceStore, (state) => state.effective.dpr);
  const dusk = useStore(appliedAppearanceStore, (state) => state.effective.look === "sky-dark");
  useAmbientLoop("drift", layer, (element) => (pan ? [viewPanAnimation(element)] : []));
  const pad = framing === "window" ? 8 : 0;
  useEffect(() => {
    const target = canvas.current;
    if (target === null) return undefined;
    let current = true;
    void artworkCrop(id, framing, w, h, pad, dpr).then(
      (bitmap) => {
        if (!current) return;
        target.width = bitmap.width;
        target.height = bitmap.height;
        target.getContext("2d")?.drawImage(bitmap, 0, 0);
        if (dusk) gradeCanvasDusk(target);
      },
      () => undefined,
    );
    return () => {
      current = false;
    };
  }, [dpr, dusk, framing, h, id, pad, w]);
  return (
    <span ref={layer} data-scope="place-view" data-part="pan">
      <canvas
        ref={canvas}
        data-scope="place-view"
        data-part="view"
        style={{ left: "0px", top: "0px", width: `${w + pad}px`, height: `${h + (pad === 0 ? 0 : 2)}px` }}
      />
    </span>
  );
}

/** A generated place's framing in each kind of window (the channel start at 0.6 of the window's zoom). */
function sceneFraming(framings: { window: Framing; peek: Framing }, framing: PlaceFraming): Framing {
  if (framing === "peek") return framings.peek;
  const [u, v, z] = framings.window;
  return framing === "start" ? [u, v, z * 0.6] : framings.window;
}

/**
 * A generated place through a window: the part of its scene the mockup's
 * framing shows (`cropCss`, `viewHtml`), drawn as an SVG picture of the view.
 */
function SceneView({ place, w, h, framing, pan }: { place: PlaceRef; w: number; h: number; framing: PlaceFraming; pan: boolean }) {
  const layer = useRef<HTMLSpanElement>(null);
  const look = useStore(appliedAppearanceStore, (state) => state.effective.look);
  useAmbientLoop("drift", layer, (element) => (pan ? [viewPanAnimation(element)] : []));
  const pad = framing === "window" ? 8 : 0;
  const width = w + pad;
  const height = h + (pad === 0 ? 0 : 2);
  const url = pictureUrls.get(pictureKey(look, `sky-${framing}-${w}x${h}`, placeKey(place), width), () => {
    const model = derivePlace(place);
    const view = framedView(w, h, sceneFraming(placeFraming(model), framing), pad, SCENE_ASPECT);
    const scale = SCENE_W / view.width;
    const region = { x: -view.left * scale, y: -view.top * scale, w: width * scale, h: height * scale };
    return svgUrl(renderPlaceRegion(model, look, region, { w: width, h: height }));
  });
  return (
    <span ref={layer} data-scope="place-view" data-part="pan">
      <img
        data-scope="place-view"
        data-part="view"
        src={url}
        alt=""
        draggable={false}
        decoding="async"
        style={{ left: "0px", top: "0px", width: `${width}px`, height: `${height}px` }}
      />
    </span>
  );
}

/** A place through a window, framed like the mockup: an artwork's crop or a generated scene's part. */
export function PlaceView({ place, w, h, framing, pan = false }: PlaceViewProps) {
  return place.kind === "artwork" ? (
    <ArtworkView id={place.id} w={w} h={h} framing={framing} pan={pan} />
  ) : (
    <SceneView place={place} w={w} h={h} framing={framing} pan={pan} />
  );
}

// ---------------------------------------------------------------------------
// Items.

/**
 * The refreshing ring: a dashed arc turning around the window (functional:
 * static under reduced motion, and while its window hides behind "+N").
 */
function SyncRing({ turning }: { turning: boolean }) {
  const ring = useRef<SVGSVGElement>(null);
  const reduced = useStore(appliedAppearanceStore, (state) => state.effective.motion === "reduced");
  useLayoutEffect(() => {
    if (reduced || !turning || ring.current === null) return undefined;
    const spin = spinAnimation(ring.current);
    return () => spin.cancel();
  }, [reduced, turning]);
  const circumference = 2 * Math.PI * 22;
  return (
    <svg ref={ring} data-scope="switcher" data-part="sync-ring" viewBox="0 0 46 46" focusable="false">
      <circle cx="23" cy="23" r="22" strokeDasharray={`${round1(circumference * 0.64)} ${round1(circumference)}`} />
    </svg>
  );
}

function SwitcherEntry({ props, index }: { props: SpaceSwitcherProps; index: number }) {
  const { messages } = useI18n();
  const bindings = useSwitcherItem(props, index);
  // The peek places its nub under this window.
  const [anchor, setAnchor] = useState<HTMLButtonElement | null>(null);
  const Peek = useDecor("SpacePeek");
  const item = props.items[index];
  const current = item.id === props.currentId;
  const shown = !props.hidden.has(index);

  switch (item.kind) {
    case "space": {
      const mentions = item.attention !== null && item.attention > 0 ? item.attention : null;
      const unread = mentions === null && item.unread !== null && item.unread > 0;
      const button = (
        <button
          type="button"
          data-scope="switcher"
          data-part="item"
          {...bindings}
          ref={(node) => {
            bindings.ref(node);
            if (node !== null) setAnchor(node);
          }}
        >
          <span data-scope="switcher" data-part="thumb-frame" aria-hidden="true">
            <span data-scope="switcher" data-part="thumb">
              {/* A hidden item's view stands still (no loop on an invisible element); remounted when shown. */}
              <PlaceView key={shown ? "pan" : "still"} place={item.place} w={42} h={42} framing="window" pan={shown} />
            </span>
            {item.refreshing && <SyncRing turning={shown} />}
            {!current && mentions !== null && (
              <span data-scope="switcher" data-part="badge" data-kind="count" data-type="badge">
                {formatCount(mentions)}
              </span>
            )}
            {!current && unread && <span data-scope="switcher" data-part="badge" data-kind="dot" />}
            {!current && item.voiceLive === true && <span data-scope="switcher" data-part="voice" />}
          </span>
        </button>
      );
      return (
        <HubHoverCard label={item.name} size="sm" content={<Peek item={item} anchor={anchor} />}>
          {button}
        </HubHoverCard>
      );
    }
    case "person": {
      const name = item.name ?? shortId(item.accountId);
      return (
        <HubTooltip content={<span lang={userTextLang(name)}>{name}</span>}>
          <button type="button" data-scope="switcher" data-part="item" {...bindings}>
            <span data-scope="switcher" data-part="thumb-frame" aria-hidden="true">
              <span data-scope="switcher" data-part="thumb">
                <HubAvatar seed={item.accountId} name={name} size="compact" standalone={false} />
              </span>
            </span>
          </button>
        </HubTooltip>
      );
    }
    case "device":
      return (
        <HubTooltip content={item.isLocal ? messages.shell.identity.thisDevice : shortId(item.deviceId)}>
          <button type="button" data-scope="switcher" data-part="item" {...bindings}>
            <span data-scope="switcher" data-part="thumb-frame" aria-hidden="true">
              <span data-scope="switcher" data-part="thumb" data-glyph="">
                <Laptop size={18} />
              </span>
            </span>
          </button>
        </HubTooltip>
      );
    case "group":
      return (
        <HubTooltip content={<span lang={userTextLang(item.label)}>{item.label}</span>}>
          <button type="button" data-scope="switcher" data-part="item" {...bindings}>
            <span data-scope="switcher" data-part="thumb-frame" aria-hidden="true">
              <span data-scope="switcher" data-part="thumb" data-glyph="">
                <Folder size={18} />
              </span>
              <span data-scope="switcher" data-part="badge" data-kind="count" data-quiet="" data-type="badge">
                {formatCount(item.children.length)}
              </span>
            </span>
          </button>
        </HubTooltip>
      );
    case "create":
    case "join":
      return (
        <HubTooltip content={bindings["aria-label"]}>
          <button type="button" data-scope="switcher" data-part="item" data-action="" {...bindings}>
            <span data-scope="switcher" data-part="thumb-frame" aria-hidden="true">
              <span data-scope="switcher" data-part="thumb" data-glyph="">
                {item.kind === "create" ? <Plus size={18} /> : <Link2 size={18} />}
              </span>
            </span>
          </button>
        </HubTooltip>
      );
  }
}

function MoreEntry({ props }: { props: SpaceSwitcherProps }) {
  const bindings = props.moreProps();
  const count = props.hidden.size;
  const attention = [...props.hidden].some((index) => {
    const item = props.items[index];
    return item?.kind === "space" && ((item.unread ?? 0) > 0 || (item.attention ?? 0) > 0);
  });
  return (
    <HubTooltip content={bindings["aria-label"]}>
      <button type="button" data-scope="switcher" data-part="item" data-action="" {...bindings}>
        <span data-scope="switcher" data-part="thumb-frame" aria-hidden="true">
          <span data-scope="switcher" data-part="thumb" data-glyph="">
            <span data-scope="switcher" data-part="code" data-type="badge">
              +{formatCount(count)}
            </span>
          </span>
          {attention && <span data-scope="switcher" data-part="badge" data-kind="dot" />}
        </span>
      </button>
    </HubTooltip>
  );
}

/**
 * The room the row may take in the sky bar: the bar's width less every other
 * pill in its flow, the gaps between them, and the flexible gap and the
 * status cell (the trail gap) at their minimum. It never depends on how many
 * items the row shows.
 */
function availableWidth(list: HTMLElement): number {
  const root = list.closest<HTMLElement>('[data-scope="switcher"][data-part="root"]');
  const bar = root?.parentElement ?? null;
  const own = getComputedStyle(list);
  const padding = Number.parseFloat(own.paddingLeft) + Number.parseFloat(own.paddingRight);
  if (root === null || bar === null) return list.clientWidth - padding;
  const style = getComputedStyle(bar);
  const inFlow = [...bar.children].filter((child): child is HTMLElement => {
    if (!(child instanceof HTMLElement)) return false;
    const childStyle = getComputedStyle(child);
    return childStyle.position !== "absolute" && childStyle.display !== "none";
  });
  let used = Math.max(0, inFlow.length - 1) * (Number.parseFloat(style.columnGap) || 0);
  for (const child of inFlow) {
    if (child === root) continue;
    const childStyle = getComputedStyle(child);
    const margins = Number.parseFloat(childStyle.marginLeft) + Number.parseFloat(childStyle.marginRight);
    const flexible =
      (child.dataset.scope === "sky-bar" && child.dataset.part === "gap") ||
      (child.dataset.scope === "shell" && child.dataset.part === "status");
    used += (flexible ? Number.parseFloat(childStyle.minWidth) || 0 : child.offsetWidth) + margins;
  }
  const inner = bar.clientWidth - Number.parseFloat(style.paddingLeft) - Number.parseFloat(style.paddingRight);
  return inner - used - padding;
}

export function SpaceSwitcher(props: SpaceSwitcherProps) {
  const { messages } = useI18n();
  const list = useRef<HTMLUListElement>(null);
  const { items, currentId, orientation, status, hidden, onOverflow } = props;
  const currentIndex = currentId === null ? -1 : items.findIndex((item) => item.id === currentId);

  const layout = useRef({ currentIndex, onOverflow });
  useLayoutEffect(() => {
    layout.current = { currentIndex, onOverflow };
  });

  // A change of the current window moves the windows after it: they glide there instead. The
  // shift is known without reading layout (the current window's box is 6 px wider).
  const reduced = useStore(appliedAppearanceStore, (state) => state.effective.motion === "reduced");
  const shownCurrent = useRef(currentIndex);
  useLayoutEffect(() => {
    const previous = shownCurrent.current;
    shownCurrent.current = currentIndex;
    const element = list.current;
    // Under a portal the live row is covered by its mirror, which glides on its own.
    if (element === null || previous === currentIndex || reduced || portalStore.getState().phase !== "idle") return;
    for (const entry of element.querySelectorAll<HTMLElement>(':scope > [data-part="entry"]:not([data-overflow])')) {
      const index = entry.dataset.kind === "more" ? Infinity : Number(entry.dataset.index);
      if (Number.isNaN(index)) continue;
      const shrank = previous >= 0 && index > previous ? -CURRENT_GROWTH : 0;
      const grew = currentIndex >= 0 && index > currentIndex ? CURRENT_GROWTH : 0;
      const shift = shrank + grew;
      if (shift === 0) continue;
      const glide = followLayer(entry, -shift);
      entry.animate(glide.keyframes, glide.timing);
    }
  }, [currentIndex, reduced]);

  useLayoutEffect(() => {
    const element = list.current;
    if (element === null) return undefined;
    const bar = element.closest('[data-scope="shell"][data-part="titlebar"]');
    const measure = () => {
      const { currentIndex: current, onOverflow: report } = layout.current;
      const entries = [...element.querySelectorAll<HTMLElement>(':scope > [data-part="entry"][data-index]')];
      const fixed = [...element.querySelectorAll<HTMLElement>(':scope > [data-part="entry"]:is([data-kind="skeleton"], [data-kind="error"])')];
      const gap = Number.parseFloat(getComputedStyle(element).columnGap) || 0;
      const taken = fixed.reduce((sum, entry) => sum + entry.offsetWidth + gap, 0);
      const more = element.querySelector<HTMLElement>(':scope > [data-part="entry"][data-kind="more"]');
      const sizes = entries.map((entry) => entry.offsetWidth);
      report(overflowingItems(sizes, gap, availableWidth(element) - taken, (more?.offsetWidth ?? 0) + gap, current));
    };
    // The observer's first report (after layout, before paint) measures; nothing reads layout
    // inside the commit.
    const observer = new ResizeObserver(measure);
    observer.observe(element);
    if (bar !== null) {
      observer.observe(bar);
      // Another pill changing width (the status cell's minimum, the search pill's collapse) moves the room.
      for (const child of bar.children) observer.observe(child);
    }
    for (const entry of element.children) observer.observe(entry);
    return () => observer.disconnect();
  }, [items, currentIndex, status]);

  return (
    <ul
      ref={list}
      data-scope="switcher"
      data-part="list"
      data-orientation={orientation}
      data-status={status}
    >
      {status === "loading" &&
        Array.from({ length: SKELETON_ITEMS }, (_, index) => (
          <li key={`skeleton-${index}`} data-scope="switcher" data-part="entry" data-kind="skeleton" aria-hidden="true">
            <HubSkeleton shape="circle" width="short" />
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
      {items.map((item, index) => (
        <li
          key={item.id}
          data-scope="switcher"
          data-part="entry"
          data-kind={item.kind}
          data-index={index}
          data-current={item.id === currentId ? "" : undefined}
          data-overflow={hidden.has(index) ? "" : undefined}
          inert={hidden.has(index) || undefined}
        >
          <SwitcherEntry props={props} index={index} />
        </li>
      ))}
      <li
        data-scope="switcher"
        data-part="entry"
        data-kind="more"
        data-overflow={hidden.size === 0 ? "" : undefined}
        inert={hidden.size === 0 || undefined}
      >
        <MoreEntry props={props} />
      </li>
    </ul>
  );
}
