import { lazy, Suspense, useRef } from "react";
import { useStore } from "zustand";

import type { PlaceRef } from "../../state/appearance/spaceArtStore";
import { appliedAppearanceStore } from "../../shared/theme/applyAppearance";
import type { LookId } from "../../shared/theme/experiences";
import type { CatalogImageId } from "../../shared/ui/art/catalogModel";
import { useCatalogBackground } from "../../shared/ui/art/useCatalogBackground";
import { usePlaceArt } from "../../shared/ui/art/usePlaceArt";
import { profileBannerPlace } from "./profileBanner";
import { isMobileRuntime } from "../../shared/platform/mobileRuntime";

/** The phone's whole-pixel banner: desktop never fetches it or the pixel decor it draws. */
const MobilePixelProfileBanner = lazy(() => import("../../mobile/MobilePixelProfileBanner")
  .then((module) => ({ default: module.MobilePixelProfileBanner })));

/**
 * C25: a profile's banner strip, drawn by this viewer in its own look from the profile's backdrop
 * key; no key, or one this look cannot draw, shows the person's own scene (`profileBannerPlace`).
 */
export function ProfileBannerArt({
  accountId,
  banner,
}: {
  accountId: string;
  banner: string | null | undefined;
}) {
  const look = useStore(appliedAppearanceStore, (state) => state.effective.look);
  const dpr = useStore(appliedAppearanceStore, (state) => state.effective.dpr);
  const place = profileBannerPlace(accountId, banner, look);
  return place.kind === "catalog" ? (
    <CatalogBanner id={place.id} look={look} dpr={dpr} />
  ) : (
    isMobileRuntime() && look.startsWith("pixel-") ? (
      <Suspense fallback={<EmptyBanner />}>
        <MobilePixelProfileBanner place={place} />
      </Suspense>
    ) : <SceneBanner place={place} />
  );
}

function CatalogBanner({ id, look, dpr }: { id: CatalogImageId; look: LookId; dpr: number }) {
  const art = useRef<HTMLSpanElement>(null);
  useCatalogBackground(art, id, look, dpr);
  return (
    <span ref={art} data-scope="profile-banner" data-part="root" data-banner={id} aria-hidden="true"
      className="hub-has-scope hub-scope-profile-banner hub-has-part hub-part-root"
    />
  );
}

/** The banner strip before its art arrives: the same box, nothing drawn. */
function EmptyBanner() {
  return (
    <span data-scope="profile-banner" data-part="root" aria-hidden="true"
      className="hub-has-scope hub-scope-profile-banner hub-has-part hub-part-root"
    />
  );
}

function SceneBanner({ place }: { place: PlaceRef }) {
  const art = usePlaceArt({ place, kind: "thumb", size: 256 });
  return (
    <span data-scope="profile-banner" data-part="root" aria-hidden="true"
      className="hub-has-scope hub-scope-profile-banner hub-has-part hub-part-root"
    >
      {art.status === "url" && (
        <img src={art.url} loading="lazy" decoding="async" alt="" draggable={false} />
      )}
    </span>
  );
}
