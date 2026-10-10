// Catalog for profile photos and Space icons (test round 1, T9): the crop dialog both share, the
// profile photo controls in Settings and onboarding, the Space icon editor's extra lines, and the
// errors of opening, preparing and saving a picture. The Space icon's own labels stay in
// `scopedSpaces` (`setAvatar`, `removeAvatar`, `spaceAvatarLabel`).

import type { PhotoEncodeFailure } from "../../../shared/ui/photo/photoEncoding";
import type { PhotoReadError } from "../../../shared/ui/photo/photoSource";

import { platformVaultErrorMessage } from "./feedback";

export const photosMessages = {
  // The crop dialog.
  cropStageLabel:
    "Photo crop. Drag to move the picture, or use the arrow keys. Scroll, the slider, or the plus and minus keys zoom.",
  cropHelp: "Drag to move the picture. Scroll or use the slider to zoom.",
  zoom: "Zoom",
  zoomValue: (value: number) => `${Math.round(value * 100)}%`,
  opening: "Opening the picture…",
  chooseAnother: "Choose another picture",
  formats: "PNG, JPEG, WebP, GIF or BMP",

  // Why a picture could not be opened.
  readError: (reason: PhotoReadError): string => {
    switch (reason) {
      case "empty":
        return "That file is empty.";
      case "file_too_big":
        return "That picture is too large to open (over 32 MB). Choose a smaller one.";
      case "not_an_image":
        return "That file is not a picture Yappers can open. Choose a PNG, JPEG, WebP, GIF or BMP image.";
      case "too_many_pixels":
        return "That picture is too large to open (over 100 megapixels). Choose a smaller one.";
      case "too_small":
        return "That picture is too small. Choose one at least 32 pixels wide and tall.";
      case "unreadable":
        return "That picture could not be read. The file may be damaged.";
    }
  },
  // Why a cropped picture could not be prepared.
  encodeError: (reason: PhotoEncodeFailure): string => {
    switch (reason) {
      case "too_large":
        return "This picture could not be made small enough. Try another one.";
      case "unsupported":
        return "This device could not prepare the picture in a supported format.";
      case "aborted":
        return "Preparing the picture was cancelled.";
    }
  },

  // The profile photo (Settings > Profile and onboarding).
  profileLabel: "Profile photo",
  profileHint:
    "Friends and the people in your Spaces see it. It is cropped square and made small before it is sent.",
  profileOptionalHint: "Optional. Friends and the people in your Spaces see it.",
  choose: "Choose photo",
  change: "Change photo",
  remove: "Remove photo",
  profileCropTitle: "Crop your photo",
  profileUse: "Use photo",
  profileSaved: "Photo saved.",
  profileReady: "Photo ready. It is saved with your profile.",
  profileRemoved: "Photo removed.",
  profileRemoveTitle: "Remove your profile photo?",
  profileRemoveDetail:
    "Friends and the people in your Spaces see your initials instead. You can set a photo again at any time.",
  profileRemoveConfirm: "Remove photo",
  profileOffline:
    "You are offline. The photo is kept on this device and reaches other people when you are back online.",
  profileChangedElsewhere:
    "Your profile changed on another device. Reset the form to see it before you change the photo.",
  profileBusy: "Your profile is being saved. Change the photo again in a moment.",

  // What a failed save of the profile photo says: the backend's `update_profile` codes.
  saveError: (code: string | null): string => {
    switch (code) {
      case "profile_avatar_empty":
        return "That photo is empty. Try another picture.";
      case "profile_avatar_too_large":
        return "That photo is too large. Try another picture.";
      case "profile_avatar_unsupported_type":
        return "Profile photos must be PNG, WebP or JPEG pictures.";
      case "profile_avatar_animated":
        return "Animated pictures cannot be profile photos. Choose a still picture.";
      case "profile_avatar_dimensions":
        return "That photo's size is not allowed (at most 512 by 512 pixels).";
      case "profile_avatar_malformed":
        return "That photo looks damaged. Try another picture.";
      case "profile_avatar_unavailable":
        return "The photo could not be read from this device right now. Try again in a moment.";
      case "profile_refresh_pending":
        return "Photo saved. The local view has not refreshed yet.";
      default:
        return (code === null ? null : platformVaultErrorMessage(code)) ?? "The photo could not be saved.";
    }
  },

  // The Space icon editor.
  spaceHint: "Everyone in the Space sees it. Choose any picture; it is cropped square.",
  spaceCropTitle: "Crop the Space icon",
  spaceUse: "Use as icon",
  spaceRemoved: "Icon removed.",
  spaceSaved: "Icon saved.",
  spaceLoading: "Fetching the icon from other members…",
  spaceFailed: "The icon could not be fetched yet. Trying again…",
  spaceOffline:
    "You are offline. The icon is kept on this device and reaches the other members when you are back online.",
  spaceChangedNotice:
    "This Space's icon changed while you were choosing. Using yours replaces the new one for everyone.",
  spaceReplaceTitle: "Replace the Space's new icon?",
  spaceReplaceDetail:
    "Someone changed the icon while you were choosing. Yours replaces theirs for everyone in the Space.",
  spaceReplaceConfirm: "Replace icon",
  spaceNotAllowed: "You cannot change this Space's icon (any more).",
  spaceGone: "This Space is not available any more.",
} as const;
