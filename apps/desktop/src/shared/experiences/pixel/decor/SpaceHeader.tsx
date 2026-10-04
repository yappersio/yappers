import { anatomyProps } from "../../../ui/anatomy";
// Pixel City's place header (design-system 4.5 "Place header"; the mockup's
// `.place` and `.place-meta`): the Space's place in 136 px -- an artwork as
// the mockup frames it, a generated place as its pixel scene (60 x 34 cells
// at a 5 px cell snapped to device pixels) -- fading into the panel through
// a dithered edge, with the name on a cream plate (the Space menu when the
// screen gives one; its chevron shows only then). A sign states the refresh
// state only while it is true ("REFRESHING", "COULDN'T REFRESH" with Retry).
// Under it the meta line states what the app can prove: members online
// ("6 here now"), the member count, a syncing state, and "E2E" with a
// shield: a Space's channels are end-to-end encrypted.

import { ChevronDown, RefreshCw, ShieldCheck } from "lucide-react";
import { useEffect, useMemo, useRef } from "react";
import { useStore } from "zustand";

import { SpaceHeaderIcon } from "../../../../features/scopedSpaces/SpaceHeaderIcon";
import { SpaceHeaderPhoto } from "../../../../features/scopedSpaces/SpaceHeaderPhoto";
import { useI18n } from "../../../../i18n/I18nProvider";
import { appliedAppearanceStore } from "../../../theme/applyAppearance";
import type { SpaceHeaderProps } from "../../../theme/decorSlots";
import { userTextLang } from "../../../theme/userTextLang";
import { ARTWORK_SIZE, ARTWORK_SOURCE, type ArtworkId } from "../../../ui/art/artworks";
import { observeHeaderImage, type HeaderImageSource } from "../../../ui/art/artworkHeaderCrop";
import { derivePlace } from "../../../ui/art/placeModel";
import { HubMenu } from "../../../ui/primitive/HubMenu";
import { HubVisuallyHidden } from "../../../ui/primitive/HubVisuallyHidden";
import { sceneGrid } from "../art/renderPlace";
import { PixelCanvas, snappedCell } from "./PixelSprite";

/** The mockup's framing of the two artworks in the header (`artPos`, `artSize`). */
const ARTWORK_FRAMING: Readonly<Record<ArtworkId, HeaderImageSource["framing"]>> = {
  tokyo: { positionX: 0.66, positionY: 0.22, displayHeight: 262 },
  istanbul: { positionX: 0.52, positionY: 0.40, displayHeight: 250 },
};

/** Only this adapter knows the two legacy places; header ownership uses source URLs. */
function ArtworkHeader({ id, spaceId, dpr }: { id: ArtworkId; spaceId: string; dpr: number }) {
  const art = useRef<HTMLSpanElement>(null);
  const controller = useRef<ReturnType<typeof observeHeaderImage> | null>(null);
  const source = (): HeaderImageSource => ({ source: ARTWORK_SOURCE[id], sourceWidth: ARTWORK_SIZE.w,
    sourceHeight: ARTWORK_SIZE.h, dpr, framing: ARTWORK_FRAMING[id] });
  useEffect(() => {
    const element = art.current;
    if (element === null) return undefined;
    const mine = observeHeaderImage(element, source(), (url) => {
      element.style.backgroundImage = `url(${JSON.stringify(url)})`;
    });
    controller.current = mine;
    return () => { mine.dispose(); if (controller.current === mine) controller.current = null; };
  }, []);
  useEffect(() => { controller.current?.update(source()); }, [id, dpr]);
  return <span ref={art} data-scope="space-header" data-part="art" data-artwork={id} aria-hidden="true"
    style={{ backgroundPosition: "0 0", backgroundSize: "100% 100%" }}
    className="hub-has-scope hub-scope-space-header hub-has-part hub-part-art">
    <SpaceHeaderPhoto spaceId={spaceId} />
  </span>;
}

/** A generated place's scene in the header: the mockup's 60 x 34 cells at 5 px. */
const SCENE_COLS = 60;
const SCENE_ROWS = 34;
const SCENE_CELL_PX = 5;

function PlaceArt({ place, spaceId }: { place: SpaceHeaderProps["place"]; spaceId: string }) {
  const look = useStore(appliedAppearanceStore, (state) => state.effective.look);
  const dpr = useStore(appliedAppearanceStore, (state) => state.effective.dpr);
  const grid = useMemo(
    () => (place.kind === "artwork" ? null : sceneGrid(derivePlace(place), look, SCENE_COLS, SCENE_ROWS)),
    [place, look],
  );
  if (place.kind === "artwork") {
    return <ArtworkHeader id={place.id} spaceId={spaceId} dpr={dpr} />;
  }
  return (
    <span data-scope="space-header" data-part="art" aria-hidden="true" className="hub-has-scope hub-scope-space-header hub-has-part hub-part-art">
      {grid !== null && <PixelCanvas grid={grid} cell={snappedCell(SCENE_CELL_PX, dpr)} scope="space-header" part="scene" />}
      <SpaceHeaderPhoto spaceId={spaceId} />
    </span>
  );
}

export function SpaceHeader({ space, place, status, facts, onRetry, menu }: SpaceHeaderProps) {
  const { localeTag, messages } = useI18n();
  const text = messages.experiencePixel.place;
  const encryption = messages.experiencePixel.encryption;
  const lang = userTextLang(space.name);
  const format = new Intl.NumberFormat(localeTag);
  const plate = (
    <>
      <SpaceHeaderIcon spaceId={space.id} />
      <h2 data-scope="space-header" data-part="name" data-type="space-title" lang={lang} className="hub-has-scope hub-scope-space-header hub-has-part hub-part-name">
        {space.name}
      </h2>
      {menu !== undefined && <ChevronDown size={14} aria-hidden="true" data-scope="space-header" data-part="chevron" className="hub-has-scope hub-scope-space-header hub-has-part hub-part-chevron" />}
    </>
  );
  const online = facts?.online ?? null;
  const members = facts?.members ?? null;
  const syncing = facts?.syncing ?? null;
  return (
    <div data-scope="space-header" data-part="root" data-status={status} data-members={members === null ? undefined : ""} className="hub-has-scope hub-scope-space-header hub-has-part hub-part-root">
      <div data-scope="space-header" data-part="place" className="hub-has-scope hub-scope-space-header hub-has-part hub-part-place">
        <PlaceArt place={place} spaceId={space.id} />
        {(status === "refreshing" || status === "error") && (
          <p data-scope="space-header" data-part="sign" data-state={status} role="status" className="hub-has-scope hub-scope-space-header hub-has-part hub-part-sign">
            <RefreshCw size={12} aria-hidden="true" />
            <span>{status === "refreshing" ? text.refreshing : text.refreshFailed}</span>
            {status === "error" && onRetry !== undefined && (
              <button type="button" data-scope="space-header" data-part="retry" onClick={onRetry} className="hub-has-scope hub-scope-space-header hub-has-part hub-part-retry">
                {text.retry}
              </button>
            )}
          </p>
        )}
        {menu !== undefined && menu.items.length > 0 ? (
          <HubMenu
            label={menu.label}
            items={menu.items}
            trigger={{
              kind: "custom",
              render: (props) => (
                <button {...anatomyProps("button", {
...(props),
"aria-label": menu.label,
"data-scope": "space-header",
"data-part": "plate"
})}>
                  {plate}
                </button>
              ),
            }}
          />
        ) : (
          <div data-scope="space-header" data-part="plate" className="hub-has-scope hub-scope-space-header hub-has-part hub-part-plate">
            {plate}
          </div>
        )}
      </div>
      <p data-scope="space-header" data-part="meta" data-numeric="" className="hub-has-scope hub-scope-space-header hub-has-part hub-part-meta">
        {online !== null && (
          <>
            <i data-scope="space-header" data-part="online-dot" aria-hidden="true" className="hub-has-scope hub-scope-space-header hub-has-part hub-part-online-dot" />
            <b>{text.hereNow(format.format(online))}</b>
          </>
        )}
        {online !== null && members !== null && <i data-scope="space-header" data-part="sep" aria-hidden="true" className="hub-has-scope hub-scope-space-header hub-has-part hub-part-sep" />}
        {members !== null && <span>{text.members(members, format.format(members))}</span>}
        {syncing !== null && <span>{messages.shell.spaceHeader.syncing[syncing]}</span>}
        <span data-scope="space-header" data-part="e2ee" className="hub-has-scope hub-scope-space-header hub-has-part hub-part-e2ee">
          <ShieldCheck size={12} aria-hidden="true" />
          <span aria-hidden="true">{encryption.short}</span>
          <HubVisuallyHidden>{encryption.full}</HubVisuallyHidden>
        </span>
      </p>
    </div>
  );
}
