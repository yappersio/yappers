// Space presence and typing for the scoped preview backend:
// `scoped_space_presence`, the per-device `get_presence_settings` /
// `set_presence_settings` pair (Settings, P9) and `scoped_set_typing`. Also
// scripts one peer typing in a mockup world's active text channel
// (`scoped-typing-changed`), for the four concepts whose own #chat frame
// shows a typing indicator, so a members panel or composer under P3/P4 can
// see the signal without a second account to drive it from.
//
// Online/offline, last-seen and link are derived, not stored: pure functions
// of a Space's own membership and (for a live session) its connected voice
// channel (`spacePresenceMember`, scoped-state.mjs), so they need no extra
// per-member fixture data and stay deterministic across runs.

import { accountId, channelId, spaceId } from "./ids.mjs";
import { refuse, scope } from "./scoped-context.mjs";
import { channelModeFor, spacePresenceMember } from "./scoped-state.mjs";

export const TYPING_CHANGED_EVENT = "scoped-typing-changed";

/**
 * Every mockup world with its own scripted typist, by `context.world.scenario`
 * (batch A round item 4: night's already shipped, lens/horizon/relay added
 * here; sky and pixel show no typing indicator in their own #chat frame).
 */
const TYPING_SCRIPTS = {
  // night mockup line ~1281: "<b>Deniz</b> is typing...", not lucas (P3 visual review).
  "mockup-night": {
    spaceId: spaceId("night-tokyo"),
    channelId: channelId("night-tokyo", "general"),
    typistAccountId: accountId("night-deniz-8"),
  },
  // lens mockup line ~1131: "<b>Mei</b> is typing...".
  "mockup-lens": {
    spaceId: spaceId("lens-tokyo"),
    channelId: channelId("lens-tokyo", "trip-planning"),
    typistAccountId: accountId("lens-mei"),
  },
  // horizon mockup line ~1273: "<b>Deniz</b> is typing...".
  "mockup-horizon": {
    spaceId: spaceId("horizon-tokyo"),
    channelId: channelId("horizon-tokyo", "general"),
    typistAccountId: accountId("horizon-deniz"),
  },
  // relay mockup line ~1402: "<b>Deniz</b> is typing...".
  "mockup-relay": {
    spaceId: spaceId("relay-tky"),
    channelId: channelId("relay-tky", "general"),
    typistAccountId: accountId("relay-deniz"),
  },
};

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
    // Preview only (a scenario's steps, the console): one member of a Space whose presence is
    // scripted (fixtures/link-maps.mjs) comes, goes or changes its link, and the app is told with
    // the `spacePresence` invalidation, as a peer doing the same would.
    preview_set_member_presence(args) {
      const space = context.memberSpace(args.spaceId);
      if (space.presence === null) refuse("scoped_rejected");
      space.presence.people[args.accountId] = {
        online: args.online === true,
        link: args.online === true && args.link ? { ...args.link } : null,
      };
      context.invalidate(scope.spacePresence(space.spaceId));
      return null;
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
 * `tick()` advances a scripted mockup world's one typist by one shared
 * voice-tick frame; every other world (including a mockup with no typist of
 * its own) is a no-op, so its screenshots never change on their own (the
 * owner's brief for wave 3).
 */
export function typingScript(context) {
  let frame = 0;
  let wasTyping = false;
  return {
    tick() {
      const script = TYPING_SCRIPTS[context.world.scenario];
      if (script === undefined) return;
      const typing = frame % SCRIPT_LENGTH < SCRIPT_ON_FRAMES;
      frame += 1;
      if (typing === wasTyping) return;
      wasTyping = typing;
      context.emit(TYPING_CHANGED_EVENT, {
        spaceId: script.spaceId,
        channelId: script.channelId,
        accountIds: typing ? [script.typistAccountId] : [],
      });
    },
  };
}
