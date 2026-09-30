// The scenario catalogue of the DM voice calls (`features/messages/calls/`, test round 1, wave 3):
// the incoming call card over another route and over a voice channel, the call's view in the
// conversation while it rings out and while it runs (with the call panel in the nav footer), and
// the calls' lines in the timeline. Each id names the world (`fixtures/dm-calls.mjs`) that starts
// in the call.

import { accountId, channelId, spaceId } from "../ids.mjs";

const TOKYO_GENERAL_ROUTE = `/spaces/${spaceId("tokyo")}/channels/${channelId("tokyo", "general")}`;
const AIKO_ROUTE = `/messages/classic/${accountId("aiko")}`;

export const DM_CALLS_SCENARIOS = [
  { id: "dm-call-incoming", world: "dm-call-incoming", route: TOKYO_GENERAL_ROUTE },
  { id: "dm-call-incoming-in-voice", world: "dm-call-incoming-in-voice", route: TOKYO_GENERAL_ROUTE },
  { id: "dm-call-ringing-out", world: "dm-call-ringing-out", route: AIKO_ROUTE },
  { id: "dm-call-in-call", world: "dm-call-in-call", route: AIKO_ROUTE },
  { id: "dm-call-log", world: "dm-call-log", route: AIKO_ROUTE },
];
