// Space presence and typing for the scoped preview backend:
// `scoped_space_presence`, the per-device `get_presence_settings` /
// `set_presence_settings` pair (Settings, P9) and `scoped_set_typing`. Also
// scripts one peer typing in the Night mockup's active text channel
// (`scoped-typing-changed`), so a members panel or composer under P3/P4 can
// see the signal without a second account to drive it from.
//
// Online/offline, last-seen and link are derived, not stored: pure functions
// of a Space's own membership and (for a live session) its connected voice
// channel (`spacePresenceMember`, scoped-state.mjs), so they need no extra
// per-member fixture data and stay deterministic across runs.

import { accountId, channelId, spaceId } from "./ids.mjs";
import { refuse } from "./scoped-context.mjs";
import { channelModeFor, spacePresenceMember } from "./scoped-state.mjs";

export const TYPING_CHANGED_EVENT = "scoped-typing-changed";

/** The only world the scripted typist plays in (`fixtures/mockups.mjs`'s `mockup-night` world). */
const NIGHT_WORLD = "mockup-night";
const NIGHT_TYPING_SPACE_ID = spaceId("night-tokyo");
const NIGHT_TYPING_CHANNEL_ID = channelId("night-tokyo", "general");
const NIGHT_TYPIST_ACCOUNT_ID = accountId("night-lucas");

/** Frames of the shared tick (~650 ms each, install-preview.mjs's own interval): typing for the first half, silent for the second. */
const SCRIPT_ON_FRAMES = 6;
const SCRIPT_OFF_FRAMES = 6;
const SCRIPT_LENGTH = SCRIPT_ON_FRAMES + SCRIPT_OFF_FRAMES;

export function presenceHandlers(context) {
  const { state } = context;

  return {
    scoped_space_presence(args) {
      const space = context.memberSpace(args.spaceId);
      const local = context.localAccountId();
      return {
        members: space.members.map((member) =>
          spacePresenceMember(space, member, local, state.voice),
        ),
        sharing: state.presence.shareStatus,
      };
    },
    get_presence_settings() {
      return { ...state.presence };
    },
    set_presence_settings(args) {
      if (typeof args.shareStatus !== "boolean" || typeof args.typingIndicators !== "boolean") {
        refuse("scoped_invalid_input");
      }
      state.presence = { shareStatus: args.shareStatus, typingIndicators: args.typingIndicators };
      return { ...state.presence };
    },
    scoped_set_typing(args) {
      const space = context.memberSpace(args.spaceId);
      const channel = context.channel(space, args.channelId);
      if (channel.channelType !== "text") refuse("scoped_rejected");
      if (channelModeFor(space, channel, context.localAccountId()) !== "read_write") {
        refuse("scoped_rejected");
      }
      context.requirePermission(space, "send_message");
      if (typeof args.typing !== "boolean") refuse("scoped_invalid_input");
      // A real backend fans this out to the Space's other devices; this
      // device never echoes its own typing back to itself, and the preview
      // has no second local account to show it to.
      return null;
    },
  };
}

/**
 * `tick()` advances the Night mockup's one scripted typist by one shared
 * voice-tick frame; every other world is a no-op, so its screenshots never
 * change on their own (the owner's brief for wave 3).
 */
export function typingScript(context) {
  let frame = 0;
  let wasTyping = false;
  return {
    tick() {
      if (context.world.scenario !== NIGHT_WORLD) return;
      const typing = frame % SCRIPT_LENGTH < SCRIPT_ON_FRAMES;
      frame += 1;
      if (typing === wasTyping) return;
      wasTyping = typing;
      context.emit(TYPING_CHANGED_EVENT, {
        spaceId: NIGHT_TYPING_SPACE_ID,
        channelId: NIGHT_TYPING_CHANNEL_ID,
        accountIds: typing ? [NIGHT_TYPIST_ACCOUNT_ID] : [],
      });
    },
  };
}
