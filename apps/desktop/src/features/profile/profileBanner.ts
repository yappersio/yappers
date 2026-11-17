// C25: the profile banner (docs/design/proposals/P-PROFILE-BANNER.md). A profile names a built-in
// backdrop by its catalog key, which each viewer draws from its own assets; every key draws in
// every look. No banner, or a key this app does not know, shows the account's default backdrop:
// the image its account id picks from the viewer's look's own set, as a Space's default backdrop
// does (`spaceArtStore`). Terminal's set holds only the black shared file, so its default comes
// from the shared dark abstracts instead (#215). The picker offers the catalog only (owner,
// 2026-10-22).

import type { ProfileBannerChange } from "../../bridge/backend";
import type { LookId } from "../../shared/theme/experiences";
import { LOOKS } from "../../shared/theme/experiences";
import { getThemePack } from "../../shared/theme/packRegistry";
import {
  catalogSet,
  isCatalogImageId,
  seededCatalogImage,
  type CatalogImageId,
} from "../../shared/ui/art/catalogModel";
import { fnv1a32 } from "../../shared/ui/art/seed";

// A look whose own catalog set holds no varied pictures (Threshold's one shared black file) seeds
// from the shared dark abstracts instead, so its profile has a picture like every other look while
// a person who chose the black image still gets it (an explicit key is never replaced).
const SHARED_DARK_PROFILE_DEFAULTS: readonly CatalogImageId[] = catalogSet("shared")
  .filter((image) => image.scheme === "dark")
  .map((image) => image.id);

function sharedDarkProfileDefault(accountId: string): CatalogImageId {
  return SHARED_DARK_PROFILE_DEFAULTS[fnv1a32(accountId) % SHARED_DARK_PROFILE_DEFAULTS.length];
}

/** The catalog image `accountId`'s banner `banner` shows in `look`. */
export function profileBannerImage(
  accountId: string,
  banner: string | null | undefined,
  look: LookId,
): CatalogImageId {
  if (isCatalogImageId(banner)) return banner;
  return getThemePack(LOOKS[look].experience).profileBannerSource === "shared-dark"
    ? sharedDarkProfileDefault(accountId)
    : seededCatalogImage(accountId, look);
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
