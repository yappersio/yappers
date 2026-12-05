// Pixel City's place header (design-system 4.5 "Place header"; the mockup's
// `.place` and `.place-meta`): the Space's place in 136 px -- an artwork as
// the mockup frames it -- fading into the panel through
// a dithered edge, with the name on a cream plate (the Space menu and Invite
// sit at the place's top-right, the Space nav's own buttons). A sign states the refresh
// state only while it is true ("REFRESHING", "COULDN'T REFRESH" with Retry).
// Under it the meta line states what the app can prove: members online
// ("6 here now"), the member count and a syncing state.

import { RefreshCw } from "lucide-react";
import { useRef } from "react";
import { useStore } from "zustand";

import { SpaceHeaderIcon } from "../../../../features/scopedSpaces/SpaceHeaderIcon";
import { SpaceHeaderPhoto } from "../../../../features/scopedSpaces/SpaceHeaderPhoto";
import { useI18n } from "../../../../i18n/I18nProvider";
import { appliedAppearanceStore } from "../../../theme/applyAppearance";
import type { SpaceHeaderProps } from "../../../theme/decorSlots";
import { useCatalogBackground } from "../../../ui/art/useCatalogBackground";

function PlaceArt({ place, spaceId }: { place: SpaceHeaderProps["place"]; spaceId: string }) {
  const dpr = useStore(appliedAppearanceStore, (state) => state.effective.dpr);
  const art=useRef<HTMLSpanElement>(null);useCatalogBackground(art,place.id,dpr,true);
  return <span ref={art} data-scope="space-header" data-part="art" data-catalog={place.id} aria-hidden="true" style={{backgroundPosition:"0 0",backgroundSize:"100% 100%"}} className="hub-has-scope hub-scope-space-header hub-has-part hub-part-art"><SpaceHeaderPhoto spaceId={spaceId}/></span>;
}

export function SpaceHeader({ space, place, status, facts, onRetry }: SpaceHeaderProps) {
  const { localeTag, messages } = useI18n();
  const text = messages.experiencePixel.place;
  const format = new Intl.NumberFormat(localeTag);
  const plate = (
    <>
      <SpaceHeaderIcon spaceId={space.id} />
      <h2 data-scope="space-header" data-part="name" data-type="space-title" data-user-text="" className="hub-has-scope hub-scope-space-header hub-has-part hub-part-name">
        {space.name}
      </h2>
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
        <div data-scope="space-header" data-part="plate" className="hub-has-scope hub-scope-space-header hub-has-part hub-part-plate">
          {plate}
        </div>
      </div>
      <p data-scope="space-header" data-part="meta" data-numeric="" className="hub-has-scope hub-scope-space-header hub-has-part hub-part-meta">
        {online !== null && (
          <>
            {online > 0 && <i data-scope="space-header" data-part="online-dot" aria-hidden="true" className="hub-has-scope hub-scope-space-header hub-has-part hub-part-online-dot" />}
            <b>{text.hereNow(format.format(online))}</b>
          </>
        )}
        {online !== null && members !== null && <i data-scope="space-header" data-part="sep" aria-hidden="true" className="hub-has-scope hub-scope-space-header hub-has-part hub-part-sep" />}
        {members !== null && <span>{text.members(members, format.format(members))}</span>}
        {syncing !== null && <span>{messages.shell.spaceHeader.syncing[syncing]}</span>}
      </p>
    </div>
  );
}
