// The Space banner and the channel cover: their editor in settings (set, replace, focal point,
// remove) and the errors of preparing the picture. Both are at most 1600 x 400 px and 400 KB,
// and every member sees them.

import type { CoverEncodeFailure } from "../../../features/scopedSpaces/coverEncoding";

export const coversMessages = {
  bannerLabel: "Space banner",
  coverLabel: "Cover",
  bannerHint: "Shown across the top of the channel list for every member. Up to 1600 x 400 px, 400 KB.",
  coverHint: "Shown behind the channel's header for every member. Up to 1600 x 400 px, 400 KB.",
  choose: "Choose image",
  replace: "Replace image",
  remove: "Remove",
  save: "Save",
  saveFocal: "Save focal point",
  cancel: "Cancel",
  opening: "Opening the picture…",
  preparing: "Preparing the image…",
  saving: "Saving…",
  saved: (banner: boolean): string => (banner ? "Banner saved." : "Cover saved."),
  removed: (banner: boolean): string => (banner ? "Banner removed." : "Cover removed."),
  removeTitle: (banner: boolean): string => (banner ? "Remove the Space banner?" : "Remove the channel cover?"),
  removeDetail: (banner: boolean): string => (banner ? "Everyone sees the Space's icon or generated art instead." : "The channel header shows without a picture."),
  removeConfirm: (banner: boolean): string => (banner ? "Remove banner" : "Remove cover"),
  loading: "Fetching the image from other members…",
  failed: "The image could not be fetched yet. Trying again…",
  focalLabel: "Focal point",
  focalValue: (x: number, y: number): string => `Horizontal ${x}%, vertical ${y}%`,
  focalHelp: "Click or drag the picture, or use the arrow keys (Shift for small steps), to choose the part that stays in view when it is cropped.",
  encodeError: (reason: CoverEncodeFailure): string => {
    switch (reason) {
      case "too_large":
        return "This image could not be made small enough (400 KB). Try another one.";
      case "unsupported":
        return "This device could not prepare the image in a supported format.";
      case "aborted":
        return "Preparing the image was cancelled.";
    }
  },
} as const;
