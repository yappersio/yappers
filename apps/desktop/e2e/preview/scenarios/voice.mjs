// P5's scenario catalogue (hub-rebuild-plan.md 6.3). P0's first version,
// built against today's voice panel (`features/scopedSpaces/ScopedVoicePanel*`);
// P5 extends this to the full list (the stage, tiles, reconnecting, PTT
// transmitting, and so on) once it builds the Discord-like voice stage.

import { channelId, spaceId } from "../ids.mjs";

export const VOICE_SCENARIOS = [
  {
    id: "voice-stage-not-joined",
    world: "default",
    route: `/spaces/${spaceId("tokyo")}/channels/${channelId("tokyo", "lounge")}`,
  },
  {
    id: "voice-stage",
    world: "voice-connected",
    route: `/spaces/${spaceId("tokyo")}/channels/${channelId("tokyo", "lounge")}`,
  },
];
