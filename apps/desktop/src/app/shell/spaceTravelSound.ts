// Which way a Space travel sounds (test round 1, T47): forward when the destination is further
// down the list of Spaces than the one on screen, or when the travel starts from somewhere that
// is no Space (Home, a chat, Settings); back when it is further up. The list is the switcher's
// order, so Ctrl+Alt+Up is always the back cue and Ctrl+Alt+Down the forward one.

import type { UISoundEvent } from "../sounds/uiSounds";

export function spaceTravelSound(
  spaces: readonly { spaceId: string }[],
  fromSpaceId: string | null,
  toSpaceId: string,
): Extract<UISoundEvent, "travelForward" | "travelBack"> {
  if (fromSpaceId === null) return "travelForward";
  const from = spaces.findIndex((space) => space.spaceId === fromSpaceId);
  const to = spaces.findIndex((space) => space.spaceId === toSpaceId);
  return from !== -1 && to !== -1 && to < from ? "travelBack" : "travelForward";
}
