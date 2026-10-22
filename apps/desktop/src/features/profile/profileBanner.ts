// C25: the profile banner (docs/design/proposals/P-PROFILE-BANNER.md). A profile names a built-in
// backdrop by its catalog key, which each viewer draws from its own assets in its own look. No
// banner, or a key this look cannot draw, shows the account's default backdrop: the catalog image
// its account id picks in that look, as a Space's default backdrop does (`spaceArtStore`). The
// picker offers the catalog only (owner, 2026-10-22: the generated scenes were poor presets).

import type { ProfileBannerChange } from "../../bridge/backend";
import type { LookId } from "../../shared/theme/experiences";
import {
  catalogImage,
  defaultCatalogImage,
  isCatalogImageId,
  type CatalogImageId,
} from "../../shared/ui/art/catalogModel";

/** The catalog image `accountId`'s banner `banner` shows in `look`. */
export function profileBannerImage(
  accountId: string,
  banner: string | null | undefined,
  look: LookId,
): CatalogImageId {
  return isCatalogImageId(banner) && catalogImage(banner, look) !== null
    ? banner
    : defaultCatalogImage(accountId, look).id;
}

/**
 * The draft banner after the picker picks `picked`: picking the image the saved banner shows keeps
 * the saved banner (none stays none); any other image becomes the banner.
 */
export function profileBannerPick(
  saved: string | null | undefined,
  picked: string,
  accountId: string,
  look: LookId,
): string | null {
  return picked === profileBannerImage(accountId, saved, look) ? (saved ?? null) : picked;
}

/** What saving does with the banner: nothing unless the draft differs from the saved one. */
export function profileBannerChange(
  saved: string | null | undefined,
  draft: string | null,
): ProfileBannerChange {
  return draft === null || draft === (saved ?? null) ? { kind: "keep" } : { kind: "set", key: draft };
}
