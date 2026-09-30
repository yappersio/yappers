import { describe, expect, it } from "vitest";

import { encodePhoto, outputSides, type PhotoEncoder } from "../../shared/ui/photo/photoEncoding";

import { encodeScopedSpaceAvatar, SCOPED_SPACE_AVATAR_MAX_BYTES } from "./scopedAvatarActions";
import { SPACE_ICON_SIDES, spaceIconSpec } from "./spaceIconPhoto";

describe("the Space icon's spec", () => {
  it("only ever writes what the backend accepts: PNG or JPEG, never WebP", () => {
    for (const transparent of [true, false]) {
      const { formats } = spaceIconSpec(transparent);
      expect([...formats].sort()).toEqual(["image/jpeg", "image/png"]);
    }
  });

  it("tries the lossless PNG first for a picture with see-through pixels, JPEG first for a photo", () => {
    expect(spaceIconSpec(true).formats[0]).toBe("image/png");
    expect(spaceIconSpec(false).formats[0]).toBe("image/jpeg");
  });

  it("stays within the backend's byte and pixel limits", () => {
    const spec = spaceIconSpec(false);
    expect(spec.maxBytes).toBeLessThanOrEqual(SCOPED_SPACE_AVATAR_MAX_BYTES);
    expect(Math.max(...SPACE_ICON_SIDES)).toBeLessThanOrEqual(1_024);
    expect(outputSides(spec, 4_000)[0]).toBe(SPACE_ICON_SIDES[0]);
    // A small picture is not enlarged.
    expect(outputSides(spec, 90)).toEqual([90]);
  });

  it("gives a result the Space avatar encoder takes, and steps down when a photo is too heavy", async () => {
    // Bigger than the target at the first sides, so the ladder steps down to 256.
    const encoder: PhotoEncoder = {
      async encode(side, type) {
        return new Blob([new Uint8Array(side > 256 ? 300 * 1024 : 40 * 1024)], { type });
      },
    };
    const result = await encodePhoto(encoder, spaceIconSpec(false), 2_000);
    expect(result.kind).toBe("encoded");
    if (result.kind !== "encoded") return;
    expect(result.photo).toMatchObject({ mediaType: "image/jpeg", side: 256 });
    expect(encodeScopedSpaceAvatar(result.photo.bytes, result.photo.mediaType).kind).toBe("valid");
  });
});
