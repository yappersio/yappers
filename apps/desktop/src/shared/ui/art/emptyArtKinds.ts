// The kinds of empty-state art (design-system 11.8) as a runtime list, for
// galleries, tests and renderers that iterate them. The union itself is
// `EmptyArtKind` in `shared/theme/decorSlots.tsx`; the check below fails to
// compile when the list and the union differ.

import type { EmptyArtKind } from "../../theme/decorSlots";

export const EMPTY_ART_KINDS = [
  "no-spaces",
  "no-channels",
  "pick-space",
  "no-messages-dm",
  "voice-empty",
  "blank-canvas",
  "no-friends",
  "no-requests",
  "no-ignored",
  "no-blocked",
  "no-results",
  "no-activity",
  "nothing-needs-you",
  "history-pending",
  "only-this-device",
  "offline",
  "error",
  "not-found",
] as const satisfies readonly EmptyArtKind[];

type Listed = (typeof EMPTY_ART_KINDS)[number];
/** Compiles only when every kind of the union is listed. */
const coversUnion: [Exclude<EmptyArtKind, Listed>] extends [never] ? true : never = true;
void coversUnion;

/** The motif families of design-system 11.8; each kind belongs to one. */
export type EmptyArtFamily = "place" | "start" | "people" | "nothing" | "waiting" | "devices" | "trouble";

export const EMPTY_ART_FAMILY: Record<EmptyArtKind, EmptyArtFamily> = {
  "no-spaces": "place",
  "no-channels": "place",
  "pick-space": "place",
  "no-messages-dm": "start",
  "voice-empty": "start",
  "blank-canvas": "start",
  "no-friends": "people",
  "no-requests": "people",
  "no-ignored": "people",
  "no-blocked": "people",
  "no-results": "nothing",
  "no-activity": "nothing",
  "nothing-needs-you": "nothing",
  "history-pending": "waiting",
  "only-this-device": "devices",
  offline: "trouble",
  error: "trouble",
  "not-found": "trouble",
};

/** Edge sizes of the three empty-art sizes, in CSS px. */
export const EMPTY_ART_PX = { inline: 48, panel: 96, page: 200 } as const;
