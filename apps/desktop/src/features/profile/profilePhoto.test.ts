import { describe, expect, it } from "vitest";

import {
  PROFILE_AVATAR_MAX_BYTES,
  PROFILE_AVATAR_MAX_DIMENSION,
  type ProfileSnapshot,
} from "../../bridge/backend";
import { encodePhoto, outputSides, type PhotoEncoder } from "../../shared/ui/photo/photoEncoding";
import { analyzeProfileDraft } from "../onboarding/create/profileDraft";

import {
  PROFILE_PHOTO_SIDES,
  PROFILE_PHOTO_SPEC,
  avatarChangeOf,
  photoChangeBlock,
  planProfilePhotoSave,
} from "./profilePhoto";

const SAVED: ProfileSnapshot = {
  displayName: "Deniz",
  about: "Building Yappers.",
  status: null,
  hasAvatar: false, photoHash: null, banner: null, automated: false,
  revision: 3,
};

describe("the profile photo's spec", () => {
  it("meets the backend's limits: WebP first, JPEG after, under the byte limit and the side limit", () => {
    expect(PROFILE_PHOTO_SPEC.formats).toEqual(["image/webp", "image/jpeg"]);
    expect(PROFILE_PHOTO_SPEC.maxBytes).toBe(PROFILE_AVATAR_MAX_BYTES);
    expect(Math.max(...PROFILE_PHOTO_SIDES)).toBeLessThanOrEqual(PROFILE_AVATAR_MAX_DIMENSION);
    // A small picture is not enlarged past its own size.
    expect(outputSides(PROFILE_PHOTO_SPEC, 100)).toEqual([100, 96, 64]);
  });

  it("falls back to JPEG where the webview has no WebP encoder, and steps down to fit", async () => {
    const encoder: PhotoEncoder = {
      async encode(side, type, quality) {
        // WKWebView answers a PNG for WebP; a JPEG is over the limit above 128 px.
        if (type === "image/webp") return new Blob([new Uint8Array(10)], { type: "image/png" });
        const size = side > 128 ? PROFILE_AVATAR_MAX_BYTES + 1 : Math.round(quality * 20_000);
        return new Blob([new Uint8Array(size)], { type });
      },
    };
    const result = await encodePhoto(encoder, PROFILE_PHOTO_SPEC, 3_000);
    expect(result.kind).toBe("encoded");
    if (result.kind !== "encoded") return;
    expect(result.photo.mediaType).toBe("image/jpeg");
    expect(result.photo.side).toBe(128);
    expect(result.photo.bytes.length).toBeLessThanOrEqual(PROFILE_AVATAR_MAX_BYTES);
  });

  it("fails as too large when even the smallest side is over the limit", async () => {
    const encoder: PhotoEncoder = {
      encode: async (_side, type) => new Blob([new Uint8Array(PROFILE_AVATAR_MAX_BYTES + 1)], { type }),
    };
    expect(await encodePhoto(encoder, PROFILE_PHOTO_SPEC, 3_000)).toEqual({ kind: "failed", reason: "too_large" });
  });
});

describe("when a photo change must wait", () => {
  it("waits for a save under way, and for a profile that changed elsewhere", () => {
    expect(photoChangeBlock({ busy: false, stale: false })).toBeNull();
    expect(photoChangeBlock({ busy: true, stale: false })).toBe("busy");
    expect(photoChangeBlock({ busy: false, stale: true })).toBe("stale");
    // A save under way is the more urgent reason to wait.
    expect(photoChangeBlock({ busy: true, stale: true })).toBe("busy");
  });
});

describe("saving a photo apart from the form's text", () => {
  it("sends the saved profile's own text, never the draft", () => {
    const draft = analyzeProfileDraft("Half typed", "unsaved", "Away");
    expect(planProfilePhotoSave(SAVED, draft)).toEqual({
      kind: "save",
      text: { displayName: "Deniz", about: "Building Yappers.", status: "" },
    });
  });

  it("creates a profile from a valid draft when there is none yet, and refuses an invalid one", () => {
    expect(planProfilePhotoSave(null, analyzeProfileDraft(" Ada  L ", "hi", "Online"))).toEqual({
      kind: "save",
      text: { displayName: "Ada L", about: "hi", status: "Online" },
    });
    expect(planProfilePhotoSave(null, analyzeProfileDraft("  ", "", ""))).toEqual({
      kind: "refuse",
      code: "invalid_display_name",
    });
  });

  it("maps a change to the update_profile avatar argument", () => {
    const bytes = Uint8Array.of(1, 2, 3);
    expect(avatarChangeOf({ kind: "remove" })).toEqual({ kind: "remove" });
    expect(avatarChangeOf({ kind: "set", photo: { bytes, mediaType: "image/webp", side: 64 } })).toEqual({
      kind: "set",
      bytes,
    });
  });
});
