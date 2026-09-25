// P0's mockup-matching catalogue (hub-rebuild-plan.md 6.3, docs/design/mockups
// -- the owner's approved concept mockups, ground truth as of 2026-09-25).
// `mockup-<exp>-chat` opens the experience's active Space on its main text
// channel; `mockup-<exp>-voice` opens its voice channel. The two share one
// world per experience (`scenarios.mjs`'s `buildPreviewWorld`, world name
// `mockup-<exp>`), so they differ only in route. See `fixtures/mockups.mjs`
// for the content itself and its own status notes: "sky" is read from its
// mockup at full fidelity, the other five are placeholders pending the same
// treatment.

import { channelId, spaceId } from "../ids.mjs";
import { MOCKUP_EXPERIENCE_KEYS, MOCKUP_EXPERIENCES } from "../fixtures/mockups.mjs";

export const MOCKUPS_SCENARIOS = MOCKUP_EXPERIENCE_KEYS.flatMap((expKey) => {
  const experience = MOCKUP_EXPERIENCES[expKey];
  const world = `mockup-${expKey}`;
  const spaceKey = experience.activeSpaceKey;
  return [
    {
      id: `mockup-${expKey}-chat`,
      world,
      route: `/spaces/${spaceId(spaceKey)}/channels/${channelId(spaceKey, experience.chatChannelKey)}`,
    },
    {
      id: `mockup-${expKey}-voice`,
      world,
      route: `/spaces/${spaceId(spaceKey)}/channels/${channelId(spaceKey, experience.voiceChannelKey)}`,
    },
  ];
});
