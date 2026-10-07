// C25: the profile banner (docs/design/proposals/P-PROFILE-BANNER.md). A profile names a built-in
// backdrop by its key, which each viewer draws from its own assets in its own look. No banner, or a
// key this look cannot draw, shows the default: the person's generated scene seeded by the account
// id, variant 0.

import type { ProfileBannerChange } from "../../bridge/backend";
import type { PlaceRef } from "../../state/appearance/spaceArtStore";
import type { LookId } from "../../shared/theme/experiences";
import { catalogImage, isCatalogImageId } from "../../shared/ui/art/catalogModel";

/** The Backdrop picker's key of the default banner: the account's own scene, variant 0. */
export const DEFAULT_BANNER_KEY = "scene-0";

const SCENE_KEY = /^scene-([0-3])$/u;
/** The banner key's signed shape (`ProfileBannerKey`): 1 to 40 of `[a-z0-9-]`. */
const BANNER_KEY = /^[a-z0-9-]{1,40}$/u;

/** The place `accountId`'s banner `banner` shows in `look`. */
export function profileBannerPlace(
  accountId: string,
  banner: string | null | undefined,
  look: LookId,
): PlaceRef {
  const scene = banner === null || banner === undefined ? null : SCENE_KEY.exec(banner);
  if (scene !== null) {
    return { kind: "generated", seed: accountId, variant: Number(scene[1]) as 0 | 1 | 2 | 3 };
  }
  if (isCatalogImageId(banner) && catalogImage(banner, look) !== null) {
    return { kind: "catalog", id: banner };
  }
  return { kind: "generated", seed: accountId, variant: 0 };
}

/** The picker's value for a saved banner: the default scene when there is none. */
export function profileBannerPickerValue(banner: string | null | undefined): string {
  return banner === null || banner === undefined ? DEFAULT_BANNER_KEY : banner;
}

/**
 * What saving does with the banner: nothing unless the picked key differs from the saved one; the
 * default scene removes it; a key of no banner key's shape is never sent.
 */
export function profileBannerChange(
  saved: string | null | undefined,
  picked: string,
): ProfileBannerChange {
  if (picked === profileBannerPickerValue(saved)) return { kind: "keep" };
  if (picked === DEFAULT_BANNER_KEY) return { kind: "remove" };
  return BANNER_KEY.test(picked) ? { kind: "set", key: picked } : { kind: "keep" };
}
