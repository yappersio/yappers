// What a Space icon must be, and how the crop dialog meets it (test round 1, T9). The backend
// (`hub_net::validate_room_avatar`) accepts a PNG or a JPEG of at most 512 KiB and 1,024 pixels a
// side, and refuses WebP -- so the crop always writes PNG or JPEG, whatever the picture it started
// from. A picture with see-through pixels (a logo) tries the lossless PNG first; a photo tries
// JPEG. The icon is kept light (192 KiB), since every member's device holds it.

import type { PhotoSpec } from "../../shared/ui/photo/photoEncoding";

import { SCOPED_SPACE_AVATAR_MAX_BYTES } from "./scopedAvatarActions";

/** The most bytes the crop aims for; the backend's own limit is `SCOPED_SPACE_AVATAR_MAX_BYTES`. */
export const SPACE_ICON_TARGET_BYTES = 192 * 1024;

/** Sides from 512 pixels down: an icon shows at 120 pixels at most. */
export const SPACE_ICON_SIDES = [512, 384, 256, 192, 128] as const;

/** The crop's spec for a picture that has (`transparent`) or has not a see-through pixel. */
export function spaceIconSpec(transparent: boolean): PhotoSpec {
  return {
    formats: transparent ? ["image/png", "image/jpeg"] : ["image/jpeg", "image/png"],
    maxBytes: Math.min(SPACE_ICON_TARGET_BYTES, SCOPED_SPACE_AVATAR_MAX_BYTES),
    sides: SPACE_ICON_SIDES,
    qualities: [0.9, 0.82, 0.74, 0.66, 0.58],
  };
}
