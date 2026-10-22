import { useRef } from "react";
import { useStore } from "zustand";

import { appliedAppearanceStore } from "../../shared/theme/applyAppearance";
import { useCatalogBackground } from "../../shared/ui/art/useCatalogBackground";
import { profileBannerImage } from "./profileBanner";

/**
 * C25: a profile's banner strip, drawn by this viewer in its own look from the profile's backdrop
 * key; no key, or one this look cannot draw, shows the account's default image (`profileBannerImage`).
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
  const id = profileBannerImage(accountId, banner, look);
  const art = useRef<HTMLSpanElement>(null);
  useCatalogBackground(art, id, look, dpr);
  return (
    <span ref={art} data-scope="profile-banner" data-part="root" data-banner={id} aria-hidden="true"
      className="hub-has-scope hub-scope-profile-banner hub-has-part hub-part-root"
    />
  );
}
