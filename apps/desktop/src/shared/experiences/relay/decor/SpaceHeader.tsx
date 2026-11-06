import { anatomyProps } from "../../../ui/anatomy";
// Relay's place card (design-system 4.6 "Place card"; the mockup's
// `section.place` and `.syncbar`): the Space's place in full colour with
// static scanlines, a bottom and a top gradient, the lime sweep line
// crossing every 7 s (ambient, only while the card is on screen), the Space
// menu's own plate chevron in its corner (from `menu`), the huge condensed name and the meta
// line under it, then the 30 px sync row while refreshing or after a failure.
// Its live region stays mounted; the row's chrome collapses when calm. The
// meta line carries the online, member and syncing facts the app can prove; the sync row shows
// the refresh state only while it is true ("REFRESHING", "REFRESH FAILED",
// Retry after a failure). The picture is the place's world bitmap
// framed as the relay jump frames it and scaled to the card, redrawn once a
// resize settles, so the card shows exactly what the jump bursts out of.

import { ChevronDown, RefreshCw } from "lucide-react";
import { createRef, useLayoutEffect, useMemo, useRef, useSyncExternalStore } from "react";

import { useShellDrawer, useShellMetrics } from "../../../../app/shell/RegionSlots";
import { SpaceHeaderIcon } from "../../../../features/scopedSpaces/SpaceHeaderIcon";
import { SpaceHeaderPhoto } from "../../../../features/scopedSpaces/SpaceHeaderPhoto";
import { useI18n } from "../../../../i18n/I18nProvider";
import type { SpaceHeaderProps } from "../../../theme/decorSlots";
import { catalogImage } from "../../../ui/art/catalogModel";
import { usePlaceArt } from "../../../ui/art/usePlaceArt";
import { useAmbientLoop } from "../../../ui/motion/ambientPolicy";
import { windowSizeStore } from "../../../ui/portal/worldBakeQueue";
import { HubButton } from "../../../ui/primitive/HubButton";
import { HubMenu } from "../../../ui/primitive/HubMenu";
import { SWEEP_KEYS, SWEEP_MS } from "../portal/curves";
import { drawCover } from "./Texture";

/** Where a place card frames its place (the mockup's `pos`, 60 % 36 %). */
const PLACE_FOCUS = { x: 0.6, y: 0.36 } as const;
/** The window size a server render sees (no window). */
const NO_WINDOW = { width: 0, height: 0 };

/**
 * A canvas showing a place's world, redrawn when the texture changes or a
 * resize settles. `portal` frames it as the relay jump's covered area does
 * (everything right of the door column and under the title bar), scaled to
 * the canvas's width: the place card then shows exactly the picture the jump
 * bursts out of and collapses into.
 */
export function PlaceCanvas({ place, part, portal = false }: { place: SpaceHeaderProps["place"]; part: string; portal?: boolean }) {
  const canvas = useRef<HTMLCanvasElement>(null);
  const art = usePlaceArt({ place, kind: "world" });
  const key = art.status === "bitmap" ? art.key : null;
  const size = useSyncExternalStore(windowSizeStore.subscribe, windowSizeStore.getSnapshot, () => NO_WINDOW);
  // Drawn in the next animation frame, before it paints: the card's box is read where that frame
  // lays out anyway, never in the commit that mounts it (a Space arrival).
  useLayoutEffect(() => {
    const element = canvas.current;
    if (element === null || key === null) return undefined;
    const draw = requestAnimationFrame(() => {
      const box = element.getBoundingClientRect();
      const frame = portal ? { w: window.innerWidth - box.left, h: window.innerHeight - box.top } : undefined;
      // A card of its own (the Home greeting) crops around the artwork's own focal point (test
      // 0.0.1 #34); the portal frame keeps the jump's framing.
      const focus = portal ? PLACE_FOCUS : catalogImage(place.id).focus;
      drawCover(element, key, focus.x, focus.y, frame);
    });
    return () => cancelAnimationFrame(draw);
  }, [key, size, portal, place.id]);
  return <canvas ref={canvas} {...anatomyProps("canvas", {
"data-scope": "relay-place",
"data-part": part,
"data-ready": key === null ? undefined : "",
"aria-hidden": "true"
})} />;
}

export function SpaceHeader({ space, place, status, facts, onRetry, menu }: SpaceHeaderProps) {
  const { localeTag, messages } = useI18n();
  const text = messages.experienceRelay.place;
  const shellText = messages.shell.spaceHeader;
  const format = new Intl.NumberFormat(localeTag);
  const calm = status !== "refreshing" && status !== "error";
  const online = facts?.online ?? null;
  const members = facts?.members ?? null;
  const syncing = facts?.syncing ?? null;
  // The sweep runs only while the card is on screen (not in a closed nav drawer).
  const metrics = useShellMetrics();
  const drawer = useShellDrawer();
  const unseen = metrics.drawer && !drawer.open;
  const sweep = useMemo(() => createRef<HTMLSpanElement>(), [unseen]);
  useAmbientLoop("drift", sweep, (element) =>
    unseen
      ? []
      : [
          element.animate(
            SWEEP_KEYS.map((key) => ({ offset: key.at, transform: `translateY(${key.y * 100}%)`, opacity: key.opacity })),
            { duration: SWEEP_MS, iterations: Infinity },
          ),
        ],
  );
  return (
    <>
      <section data-scope="space-header" data-part="root" data-status={status} className="hub-has-scope hub-scope-space-header hub-has-part hub-part-root">
        <PlaceCanvas place={place} part="art" portal />
        <SpaceHeaderPhoto spaceId={space.id} />
        <span data-scope="space-header" data-part="shade" data-decor="" aria-hidden="true" className="hub-has-scope hub-scope-space-header hub-has-part hub-part-shade" />
        <span ref={sweep} data-scope="space-header" data-part="sweep" data-decor="" aria-hidden="true" className="hub-has-scope hub-scope-space-header hub-has-part hub-part-sweep" />
        <div data-scope="space-header" data-part="top" className="hub-has-scope hub-scope-space-header hub-has-part hub-part-top">
          {menu !== undefined && menu.items.length > 0 && (
            <HubMenu
              label={menu.label}
              items={menu.items}
              trigger={{ kind: "icon", icon: <ChevronDown aria-hidden="true" size={15} /> }}
            />
          )}
        </div>
        <div data-scope="space-header" data-part="bottom" className="hub-has-scope hub-scope-space-header hub-has-part hub-part-bottom">
          <SpaceHeaderIcon spaceId={space.id} />
          <h2 data-scope="space-header" data-part="name" data-type="space-title" data-truncate="" data-user-text="" className="hub-has-scope hub-scope-space-header hub-has-part hub-part-name">
            {space.name}
          </h2>
          <span data-scope="space-header" data-part="meta" data-numeric="" className="hub-has-scope hub-scope-space-header hub-has-part hub-part-meta">
            {syncing !== null && (
              <span data-scope="space-header" data-part="syncing" className="hub-has-scope hub-scope-space-header hub-has-part hub-part-syncing">
                {shellText.syncing[syncing]}
              </span>
            )}
            {syncing !== null && (online !== null || members !== null) && (
              <span data-scope="space-header" data-part="sep" aria-hidden="true" className="hub-has-scope hub-scope-space-header hub-has-part hub-part-sep">
                {"\u00b7"}
              </span>
            )}
            {online !== null && (
              <span data-scope="space-header" data-part="online" className="hub-has-scope hub-scope-space-header hub-has-part hub-part-online">
                <span data-scope="space-header" data-part="online-dot" aria-hidden="true" className="hub-has-scope hub-scope-space-header hub-has-part hub-part-online-dot" />
                {shellText.online(format.format(online))}
              </span>
            )}
            {online !== null && members !== null && (
              <span data-scope="space-header" data-part="sep" aria-hidden="true" className="hub-has-scope hub-scope-space-header hub-has-part hub-part-sep">
                {"\u00b7"}
              </span>
            )}
            {members !== null && (
              <span data-scope="space-header" data-part="members" className="hub-has-scope hub-scope-space-header hub-has-part hub-part-members">
                {shellText.members(members, format.format(members))}
              </span>
            )}
          </span>
        </div>
      </section>
      <div data-scope="space-header" data-part="sync" data-state={calm ? "calm" : status} className="hub-has-scope hub-scope-space-header hub-has-part hub-part-sync">
        <p data-scope="space-header" data-part="sync-state" role="status" className="hub-has-scope hub-scope-space-header hub-has-part hub-part-sync-state">
          {!calm && (
            <>
              <RefreshCw size={11} aria-hidden="true" />
              <span data-scope="space-header" data-part="sync-label" className="hub-has-scope hub-scope-space-header hub-has-part hub-part-sync-label">
                {status === "refreshing" ? text.refreshing : text.refreshFailed}
              </span>
            </>
          )}
          {status === "error" && onRetry !== undefined && (
            <HubButton variant="quiet" size="xs" onClick={onRetry}>
              {shellText.retry}
            </HubButton>
          )}
        </p>
      </div>
    </>
  );
}
