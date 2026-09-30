import { describe, expect, it } from "vitest";

import { buildPreviewWorld, previewIds } from "../../e2e/preview/index.mjs";
import {
  PROFILE_AVATAR_MAX_BYTES,
  PROFILE_AVATAR_MAX_DIMENSION,
  profileAvatarMediaType,
  type AppSnapshot,
} from "../bridge/backend";

function contactsOf(snapshot: AppSnapshot) {
  return snapshot.account.state === "ready" ? snapshot.account.contacts : [];
}

function decode(base64: string): Uint8Array {
  return Uint8Array.from(atob(base64), (character) => character.charCodeAt(0));
}

describe("the preview's profile photos", () => {
  const world = buildPreviewWorld("default");

  it("holds real small PNG avatars: the bridge reads their type, and they fit the profile limits", () => {
    const photos = Object.values(world.photos);
    expect(photos.length).toBeGreaterThanOrEqual(4);
    for (const photo of photos) {
      const bytes = decode(photo.base64);
      expect(profileAvatarMediaType(bytes)).toBe("image/png");
      expect(bytes.length).toBeLessThanOrEqual(PROFILE_AVATAR_MAX_BYTES);
      const view = new DataView(bytes.buffer);
      expect(view.getUint32(16)).toBeLessThanOrEqual(PROFILE_AVATAR_MAX_DIMENSION);
      expect(view.getUint32(20)).toBeLessThanOrEqual(PROFILE_AVATAR_MAX_DIMENSION);
    }
  });

  it("marks exactly the friends that have a photo in the snapshot, at the photo's revision", () => {
    const contacts = contactsOf(world.snapshot);
    for (const contact of contacts) {
      const photo = world.photos[contact.accountId];
      expect(contact.profile?.hasAvatar ?? false, contact.accountId).toBe(photo !== undefined);
      if (photo !== undefined) expect(contact.profile?.revision).toBe(photo.revision);
    }
    expect(world.photos[previewIds.account("aiko")]).toBeDefined();
    expect(world.photos[previewIds.account("elif")]).toBeUndefined();
    // The local account starts without a photo, so a scenario can set one.
    expect(world.photos[previewIds.localAccountId]).toBeUndefined();
  });

  it("gives the concept mockups' worlds and an empty account no photos", () => {
    expect(buildPreviewWorld("mockup-sky").photos).toEqual({});
    expect(buildPreviewWorld("empty").photos).toEqual({});
    expect(buildPreviewWorld("onboarding").photos).toEqual({});
  });
});
