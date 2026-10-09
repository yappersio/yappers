import { useRef } from "react";
import { useStore } from "zustand";

import type { PlaceRef } from "../../state/appearance/spaceArtStore";
import { appliedAppearanceStore } from "../../shared/theme/applyAppearance";
import type { LookId } from "../../shared/theme/experiences";
import type { CatalogImageId } from "../../shared/ui/art/catalogModel";
import { useCatalogBackground } from "../../shared/ui/art/useCatalogBackground";
import { usePlaceArt } from "../../shared/ui/art/usePlaceArt";
import { profileBannerPlace } from "./profileBanner";
import { useMobileSlot } from "../../shared/theme/mobileKit";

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
  // The phone's kit may draw the scene its own way (Pixel's whole pixels); desktop has no kit.
  const KitBanner = useMobileSlot("MobileProfileBanner");
  return place.kind === "catalog" ? (
    <CatalogBanner id={place.id} look={look} dpr={dpr} />
  ) : (
    KitBanner !== null ? <KitBanner place={place} /> : <SceneBanner place={place} />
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
