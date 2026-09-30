// What a profile photo must be (test round 1, T9): the limits `hub_core::profile_avatar` enforces
// (`PROFILE_AVATAR_MAX_BYTES`, `PROFILE_AVATAR_MAX_DIMENSION`) and how the crop dialog meets them.
// A still WebP first, since it is the smallest for a photo; a webview that cannot encode WebP
// (macOS's WKWebView) falls back to JPEG. Each side and quality step is tried until the file fits.
// Also the rules for saving a photo apart from the profile form's text.

import { PROFILE_AVATAR_MAX_BYTES, type ProfileAvatarChange, type ProfileSnapshot } from "../../bridge/backend";
import type { EncodedPhoto, PhotoSpec } from "../../shared/ui/photo/photoEncoding";
import type { ProfileDraftAnalysis } from "../onboarding/create/profileDraft";

/** A change to the profile photo: a prepared photo, or none. */
export type ProfilePhotoChange = { kind: "set"; photo: EncodedPhoto } | { kind: "remove" };

/**
 * Sides from 384 pixels down: a photo shows at 120 pixels at most, and every Space member's card
 * carries it, so it is kept well under the 512-pixel limit.
 */
export const PROFILE_PHOTO_SIDES = [384, 256, 192, 128, 96, 64] as const;

export const PROFILE_PHOTO_SPEC: PhotoSpec = {
  formats: ["image/webp", "image/jpeg"],
  maxBytes: PROFILE_AVATAR_MAX_BYTES,
  sides: PROFILE_PHOTO_SIDES,
  qualities: [0.85, 0.75, 0.65, 0.55, 0.45],
};

/**
 * Why a photo change cannot go ahead now, else `null`: a save is under way, or the profile changed
 * on another device since this form was filled (its draft is stale until it is reset).
 */
export function photoChangeBlock(state: { busy: boolean; stale: boolean }): "busy" | "stale" | null {
  if (state.busy) return "busy";
  return state.stale ? "stale" : null;
}

/** The text a photo change is saved with. */
export interface ProfileText {
  displayName: string;
  about: string;
  status: string;
}

export type ProfilePhotoSavePlan = { kind: "save"; text: ProfileText } | { kind: "refuse"; code: string };

/**
 * The text to send with a photo change: the saved profile's own, so a half-typed draft is never
 * published by a photo change. An account with no profile yet (onboarding was skipped) gets one
 * from the draft, which must then be valid.
 */
export function planProfilePhotoSave(profile: ProfileSnapshot | null, draft: ProfileDraftAnalysis): ProfilePhotoSavePlan {
  if (profile !== null) {
    return {
      kind: "save",
      text: { displayName: profile.displayName, about: profile.about ?? "", status: profile.status ?? "" },
    };
  }
  if (!draft.canSubmit) return { kind: "refuse", code: draft.errorCode ?? "invalid_display_name" };
  return { kind: "save", text: { displayName: draft.displayName, about: draft.about, status: draft.status } };
}

/** The `update_profile` avatar argument for a change. */
export function avatarChangeOf(change: ProfilePhotoChange): ProfileAvatarChange {
  return change.kind === "set" ? { kind: "set", bytes: change.photo.bytes } : { kind: "remove" };
}
