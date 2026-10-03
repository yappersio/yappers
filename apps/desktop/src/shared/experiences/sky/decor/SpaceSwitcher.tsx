import { anatomyProps } from "../../../ui/anatomy";
// Open Sky's places row (design-system 4.1 "Places row", 9.5; the mockup's
// `.places`): every Space is a round window onto its own place, in the sky
// bar. A dotted flight line runs behind the windows. The window you are in
// is 42 px with a halo and a white "you are here" pip; the others are 36 px
// boxes whose 42 px window is drawn at scale(.857), so a change of place
// morphs the window instead of resizing its picture, and the windows it
// moves glide to their new places on the spring (FLIP). A Space with mentions
// carries a terra count, one with unread messages a white dot, one that is
// refreshing a dashed ring turning around it; live voice is a green dot.
// Groups are round windows too; `+` creates and the link window joins.
//
// Behaviour is the host's: every item spreads `useSwitcherItem` on its one
// focusable element (roving focus, keys, activation, prepare on hover, the
// context menu). More windows than the bar holds scroll (owner 2026-09-29,
// useSwitcherScroller): the wheel scrolls the row sideways, its edges fade
// into the sky where there is more, the current window scrolls into view,
// and `+` and the link window stay pinned after the row.

import { Link2, Plus, RotateCcw } from "lucide-react";
import { useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import { useStore } from "zustand";

import { useI18n } from "../../../../i18n/I18nProvider";
import { FolderArtGlyph, folderTintStyle } from "../../../../features/dock/FolderArt";
import { SpaceImageLayer } from "../../../../features/scopedSpaces/SpaceImageLayer";
import { useSwitcherItem } from "../../../../app/shell/useSwitcherItem";
import { switcherSections, useShownInSwitcher, useSwitcherScroller } from "../../../../app/shell/useSwitcherScroller";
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
import { HubButton } from "../../../ui/primitive/HubButton";
import { HubSkeleton } from "../../../ui/primitive/HubSkeleton";
import { HubTooltip } from "../../../ui/primitive/HubTooltip";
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
    <span ref={layer} data-scope="place-view" data-part="pan" className="hub-has-scope hub-scope-place-view hub-has-part hub-part-pan">
      <canvas
        ref={canvas}
        data-scope="place-view"
        data-part="view"
        style={{ left: "0px", top: "0px", width: `${w + pad}px`, height: `${h + (pad === 0 ? 0 : 2)}px` }} className="hub-has-scope hub-scope-place-view hub-has-part hub-part-view"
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
    <span ref={layer} data-scope="place-view" data-part="pan" className="hub-has-scope hub-scope-place-view hub-has-part hub-part-pan">
      <img
        data-scope="place-view"
        data-part="view"
        src={url}
        alt=""
        draggable={false}
        decoding="async"
        style={{ left: "0px", top: "0px", width: `${width}px`, height: `${height}px` }} className="hub-has-scope hub-scope-place-view hub-has-part hub-part-view"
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
    <svg ref={ring} data-scope="switcher" data-part="sync-ring" viewBox="0 0 46 46" focusable="false" className="hub-has-scope hub-scope-switcher hub-has-part hub-part-sync-ring">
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
  // Only a window the row shows turns its loops (a scrolled-away one stands still).
  const shown = useShownInSwitcher(anchor);

  switch (item.kind) {
    case "space": {
      const mentions = item.attention !== null && item.attention > 0 ? item.attention : null;
      const unread = mentions === null && item.unread !== null && item.unread > 0;
      const button = (
        <button
          type="button"
          {...anatomyProps("button", {
"data-scope": "switcher",
"data-part": "item",
...(bindings)
})}
          ref={(node) => {
            bindings.ref(node);
            if (node !== null) setAnchor(node);
          }}
        >
          <span data-scope="switcher" data-part="thumb-frame" aria-hidden="true" className="hub-has-scope hub-scope-switcher hub-has-part hub-part-thumb-frame">
            <span data-scope="switcher" data-part="thumb" className="hub-has-scope hub-scope-switcher hub-has-part hub-part-thumb">
              {/* A hidden item's view stands still (no loop on an invisible element); remounted when shown. */}
              <PlaceView key={shown ? "pan" : "still"} place={item.place} w={42} h={42} framing="window" pan={shown} />
              <SpaceImageLayer spaceId={item.spaceId} />
            </span>
            {item.refreshing && <SyncRing turning={shown} />}
            {!current && mentions !== null && (
              <span data-scope="switcher" data-part="badge" data-kind="count" data-type="badge" className="hub-has-scope hub-scope-switcher hub-has-part hub-part-badge">
                {formatCount(mentions)}
              </span>
            )}
            {!current && unread && <span data-scope="switcher" data-part="badge" data-kind="dot" className="hub-has-scope hub-scope-switcher hub-has-part hub-part-badge" />}
            {!current && item.voiceLive === true && <span data-scope="switcher" data-part="voice" className="hub-has-scope hub-scope-switcher hub-has-part hub-part-voice" />}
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
              {item.unread !== null && item.unread > 0 && (
                <span data-scope="switcher" data-part="badge" data-kind="count" data-type="badge" className="hub-has-scope hub-scope-switcher hub-has-part hub-part-badge">
                  {formatCount(item.unread)}
                </span>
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
"data-action": "",
...(bindings)
})}>
            <span data-scope="switcher" data-part="thumb-frame" aria-hidden="true" className="hub-has-scope hub-scope-switcher hub-has-part hub-part-thumb-frame">
              <span data-scope="switcher" data-part="thumb" data-glyph="" className="hub-has-scope hub-scope-switcher hub-has-part hub-part-thumb">
                {item.kind === "create" ? <Plus size={18} /> : <Link2 size={18} />}
              </span>
            </span>
          </button>
        </HubTooltip>
      );
  }
}

export function SpaceSwitcher(props: SpaceSwitcherProps) {
  const { messages } = useI18n();
  const list = useRef<HTMLUListElement>(null);
  const actionList = useRef<HTMLUListElement>(null);
  const { items, currentId, orientation, status } = props;
  const currentIndex = currentId === null ? -1 : items.findIndex((item) => item.id === currentId);
  const { places, actions } = switcherSections(items);
  const contentKey = useMemo(() => ({ items, status }), [items, status]);
  useSwitcherScroller(list, { orientation, currentId, contentKey });

  // A change of the current window moves the windows after it: they glide there instead. The
  // shift is known without reading layout (the current window's box is 6 px wider). The pinned
  // windows after the row move only while the row is not scrolling (it grows with its windows).
  const reduced = useStore(appliedAppearanceStore, (state) => state.effective.motion === "reduced");
  const shownCurrent = useRef(currentIndex);
  useLayoutEffect(() => {
    const previous = shownCurrent.current;
    shownCurrent.current = currentIndex;
    const element = list.current;
    // Under a portal the live row is covered by its mirror, which glides on its own.
    if (element === null || previous === currentIndex || reduced || portalStore.getState().phase !== "idle") return;
    const scrolling = element.hasAttribute("data-scroll-before") || element.hasAttribute("data-scroll-after");
    const entries = [
      ...element.querySelectorAll<HTMLElement>(':scope > [data-part="entry"][data-index]'),
      ...(scrolling ? [] : (actionList.current?.querySelectorAll<HTMLElement>(':scope > [data-part="entry"][data-index]') ?? [])),
    ];
    for (const entry of entries) {
      const index = Number(entry.dataset.index);
      if (Number.isNaN(index)) continue;
      const shrank = previous >= 0 && index > previous ? -CURRENT_GROWTH : 0;
      const grew = currentIndex >= 0 && index > currentIndex ? CURRENT_GROWTH : 0;
      const shift = shrank + grew;
      if (shift === 0) continue;
      const glide = followLayer(entry, -shift);
      entry.animate(glide.keyframes, glide.timing);
    }
  }, [currentIndex, reduced]);

  const entry = (index: number) => (
    <li
      key={items[index].id}
      data-scope="switcher"
      data-part="entry"
      data-kind={items[index].kind}
      data-index={index}
      data-current={items[index].id === currentId ? "" : undefined} className="hub-has-scope hub-scope-switcher hub-has-part hub-part-entry"
    >
      <SwitcherEntry props={props} index={index} />
    </li>
  );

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
              <HubSkeleton shape="circle" width="short" />
            </li>
          ))}
        {status === "error" && (
          <li data-scope="switcher" data-part="entry" data-kind="error" role="alert" className="hub-has-scope hub-scope-switcher hub-has-part hub-part-entry">
            <span data-scope="switcher" data-part="error" data-type="caption" className="hub-has-scope hub-scope-switcher hub-has-part hub-part-error">
              {messages.shell.switcher.error}
            </span>
            <HubButton size="xs" variant="ghost" icon={<RotateCcw size={14} aria-hidden="true" />} onClick={props.onRetry}>
              {messages.shell.switcher.retry}
            </HubButton>
          </li>
        )}
        {places.map(entry)}
      </ul>
      {actions.length > 0 && (
        <ul ref={actionList} data-scope="switcher" data-part="actions" data-orientation={orientation} className="hub-has-scope hub-scope-switcher hub-has-part hub-part-actions">
          {actions.map(entry)}
        </ul>
      )}
    </>
  );
}
