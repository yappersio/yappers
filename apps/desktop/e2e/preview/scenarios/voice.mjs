// P5's scenario catalogue (hub-rebuild-plan.md 6.3), for the Discord-like
// voice stage (`features/scopedSpaces/ScopedVoiceStage.tsx` and friends).

import { channelId, spaceId } from "../ids.mjs";

const TOKYO_LOUNGE_ROUTE = `/spaces/${spaceId("tokyo")}/channels/${channelId("tokyo", "lounge")}`;

export const VOICE_SCENARIOS = [
  {
    id: "voice-stage-not-joined",
    world: "default",
    route: TOKYO_LOUNGE_ROUTE,
  },
  {
    id: "voice-stage",
    world: "voice-connected",
    route: TOKYO_LOUNGE_ROUTE,
  },
  {
    id: "voice-stage-reconnecting",
    world: "voice-reconnecting",
    route: TOKYO_LOUNGE_ROUTE,
  },
  {
    id: "voice-stage-ptt-transmitting",
    world: "voice-ptt-transmitting",
    route: TOKYO_LOUNGE_ROUTE,
  },
  {
    // This device stays connected to Tokyo Crew's Lounge while the route
    // itself is a different Space, reached the only way one Space becomes
    // another: a portal. The voice panel (the footer's mini bar) has to keep
    // showing that connection under a Space it has nothing to do with.
    id: "voice-panel-through-portal",
    world: "voice-connected",
    route: `/spaces/${spaceId("istanbul")}/channels/${channelId("istanbul", "genel")}`,
  },
];
