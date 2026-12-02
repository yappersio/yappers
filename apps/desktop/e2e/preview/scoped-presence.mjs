// Space presence and typing for the scoped preview backend:
// `scoped_space_presence`, the per-device `get_presence_settings` /
// `set_presence_settings` pair (Settings, P9), the friend request sources
// pair next to it (backlog item 7h), `scoped_set_typing` and
// `scoped_channel_typers`. Also scripts one peer typing in a mockup world's
// active text channel (`scoped-typing-changed`), for the four concepts whose
// own #chat frame shows a typing indicator, so a members panel or composer
// under P3/P4 can see the signal without a second account to drive it from,
// and holds four typists in `space-several-typing`.
//
// Online/offline, last-seen and link are derived, not stored: pure functions
// of a Space's own membership and (for a live session) its connected voice
// channel (`spacePresenceMember`, scoped-state.mjs), so they need no extra
// per-member fixture data and stay deterministic across runs.

import { accountId, channelId, spaceId } from "./ids.mjs";
import { refuse, scope } from "./scoped-context.mjs";
import { channelModeFor, permissionsOf, spacePresenceMember } from "./scoped-state.mjs";

export const TYPING_CHANGED_EVENT = "scoped-typing-changed";

/** The backend's `may_mirror`: the owner, or a holder of `manage_space` or `mirror_space` (an Admin holds both). */
function mayMirror(space, account) {
  const held = permissionsOf(space, account);
  return space.ownerAccountId === account || held.includes("manage_space") || held.includes("mirror_space");
}

function mirrorBinding(context) {
  return { accountId: context.localAccountId(), localDeviceId: context.localDeviceId(),
    localDeviceGeneration: context.world.snapshot.account.deviceGeneration, sessionId: "1", networkGeneration: "1" };
}

/** A deterministic 1.2 GiB held for every mirrored Space unless a capture sets it; the disk fills only on request. */
const MIRROR_HELD_BYTES = 1_288_490_189;
const GIB = 1_073_741_824;
/** A Space newly mirrored gets 25 GB, as the backend does. */
const MIRROR_DEFAULT_LIMIT_BYTES = 25 * GIB;
function mirrorSpaces(context) {
  const state = context.state, spaceIds = [...state.mirroredSpaces].sort(), disk = state.mirrorDisk;
  return { binding: mirrorBinding(context), spaceIds, saved: true,
    status: spaceIds.map(spaceId => {
      const heldBytes = state.mirrorHeld.get(spaceId) ?? MIRROR_HELD_BYTES;
      const limitBytes = state.mirrorLimits.has(spaceId) ? state.mirrorLimits.get(spaceId) : MIRROR_DEFAULT_LIMIT_BYTES;
      return { spaceId, heldBytes, pausedForDisk: disk.paused, limitBytes, atLimit: limitBytes !== null && heldBytes >= limitBytes };
    }),
    diskPauses: disk.pauses };
}
function spaceWakers(context) {
  return { binding: mirrorBinding(context), spaceIds: [...context.state.spaceWakers].sort(), saved: true };
}
function refuseStaleMirrorBinding(request, binding) {
  if (request === null || typeof request !== "object" ||
    request.binding === null || typeof request.binding !== "object" || Object.keys(request.binding).length !== 5 ||
    Object.entries(binding).some(([key, value]) => request.binding[key] !== value)) refuse("scoped_invalid_input");
}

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
    typistAccountIds: [accountId("night-deniz-8")],
  },
  // lens mockup line ~1131: "<b>Mei</b> is typing...".
  "mockup-lens": {
    spaceId: spaceId("lens-tokyo"),
    channelId: channelId("lens-tokyo", "trip-planning"),
    typistAccountIds: [accountId("lens-mei")],
  },
  // horizon mockup line ~1273: "<b>Deniz</b> is typing...".
  "mockup-horizon": {
    spaceId: spaceId("horizon-tokyo"),
    channelId: channelId("horizon-tokyo", "general"),
    typistAccountIds: [accountId("horizon-deniz")],
  },
  // relay mockup line ~1402: "<b>Deniz</b> is typing...".
  "mockup-relay": {
    spaceId: spaceId("relay-tky"),
    channelId: channelId("relay-tky", "general"),
    typistAccountIds: [accountId("relay-deniz")],
  },
  // More than three typers are not named: "Several people are typing...". Held, never paused.
  "space-several-typing": {
    spaceId: spaceId("tokyo"),
    channelId: channelId("tokyo", "general"),
    typistAccountIds: ["aiko", "kenji", "elif", "mert"].map(accountId),
    held: true,
  },
};

/** Frames of the shared tick (~650 ms each, install-preview.mjs's own interval): typing for the first half, silent for the second. */
const SCRIPT_ON_FRAMES = 6;
const SCRIPT_OFF_FRAMES = 6;
const SCRIPT_LENGTH = SCRIPT_ON_FRAMES + SCRIPT_OFF_FRAMES;

export function presenceHandlers(context) {
  const { state } = context;
  /** The exact preview DTO of the activity status. */
  function activityStatusView() {
    return {
      enabled: state.activitySettings.enabled,
      checkedAtMs: state.activityStatus === null ? null : Date.now(),
      ...(state.activityStatus === null ? {} : { activity: state.activityStatus }),
    };
  }
  // Controlled visual fixture only: these rows are not signed network observations.
  // A changed/invalid fixture reader drops the previous reader's controls, including A -> B -> A.
  const hiddenContacts = new Map();
  let readerBinding = null;
  function presenceReader() {
    const reader = context.world.snapshot.account;
    if (reader.state !== "ready" || reader.accountId !== context.localAccountId() ||
        reader.deviceId !== context.localDeviceId() || !Number.isSafeInteger(reader.deviceGeneration) ||
        reader.deviceGeneration < 1 || reader.deviceGeneration > 0xffffffff) {
      hiddenContacts.clear(); readerBinding = null;
      refuse("friend_network_unavailable");
    }
    const binding = JSON.stringify([reader.accountId, reader.deviceId, reader.deviceGeneration]);
    if (binding !== readerBinding) { hiddenContacts.clear(); readerBinding = binding; }
    return reader;
  }

  return {
    scoped_mirror_spaces() {
      return mirrorSpaces(context);
    },
    scoped_set_mirror_space(args) {
      const request = args.request;
      refuseStaleMirrorBinding(request, mirrorBinding(context));
      if (typeof request.enabled !== "boolean" || typeof request.free !== "boolean" || (request.enabled && request.free)) refuse("scoped_invalid_input");
      if (request.enabled && !mayMirror(context.memberSpace(request.spaceId), context.localAccountId())) refuse("scoped_mirror_not_permitted");
      if (request.enabled && state.mirroredSpaces.size >= 256 && !state.mirroredSpaces.has(request.spaceId)) refuse("scoped_invalid_input");
      if (request.enabled) state.mirroredSpaces.add(request.spaceId);
      else {
        // Off forgets the limit; freeing also drops what it held.
        state.mirroredSpaces.delete(request.spaceId);
        state.mirrorLimits.delete(request.spaceId);
        if (request.free) state.mirrorHeld.delete(request.spaceId);
      }
      context.invalidate(scope.spacePresence(request.spaceId));
      return mirrorSpaces(context);
    },
    scoped_set_mirror_limit(args) {
      const request = args.request;
      refuseStaleMirrorBinding(request, mirrorBinding(context));
      const limit = request.limitBytes;
      if (!state.mirroredSpaces.has(request.spaceId) ||
        (limit !== null && (!Number.isSafeInteger(limit) || limit < GIB))) refuse("scoped_invalid_input");
      state.mirrorLimits.set(request.spaceId, limit);
      context.invalidate({ kind: "mirror" });
      return mirrorSpaces(context);
    },
    scoped_space_wake_wakers() {
      return spaceWakers(context);
    },
    scoped_set_space_wake_waker(args) {
      const request = args.request;
      refuseStaleMirrorBinding(request, mirrorBinding(context));
      if (typeof request.enabled !== "boolean") refuse("scoped_invalid_input");
      if (request.enabled && !mayMirror(context.memberSpace(request.spaceId), context.localAccountId())) refuse("scoped_wake_not_permitted");
      if (request.enabled && state.spaceWakers.size >= 256 && !state.spaceWakers.has(request.spaceId)) refuse("scoped_invalid_input");
      if (request.enabled) state.spaceWakers.add(request.spaceId);
      else state.spaceWakers.delete(request.spaceId);
      return spaceWakers(context);
    },
    // Exact contactPresenceBridge DTO, with no chosen-status or physical-link fallback.
    contact_presence() {
      const reader = presenceReader();
      const accepted = reader.contacts.filter((contact) => contact.state === "accepted" && contact.accountId !== reader.accountId);
      const partial = accepted.length > 1024 || state.spaces.length > 32;
      const shared = state.spaces.slice(0, 32).filter((space) =>
        space.members.some((member) => member.accountId === reader.accountId));
      return {
        accountId: reader.accountId, localDeviceId: reader.deviceId,
        localDeviceGeneration: reader.deviceGeneration, capturedAtMs: Date.now(), partial, refreshAtMs: null,
        people: accepted.slice(0, 1024).map((contact) => {
          const rows = shared.flatMap((space) => {
            const member = space.members.find((member) => member.accountId === contact.accountId);
            return member === undefined ? [] : [spacePresenceMember(space, member, reader.accountId, state.voice)];
          });
          const hidden = hiddenContacts.get(contact.accountId) === true;
          const online = !partial && !hidden && rows.some((row) => row.online);
          const known = !partial && rows.length > 0;
          const seen = rows.flatMap((row) => row.lastSeenMs === null ? [] : [row.lastSeenMs]);
          const activity = online ? rows.find((row) => row.activity !== undefined)?.activity : undefined;
          return { accountId: contact.accountId, state: online ? "online" : hidden || known ? "offline" : "unknown",
            hidden, lastSeenMs: !online && !hidden && known && seen.length > 0 ? Math.max(...seen) : null,
            ...(activity === undefined ? {} : { activity }) };
        }),
      };
    },
    // Preview only (the console, a capture): the data volume fills or frees, pausing or resuming
    // mirror fetching, and the app is told with the `mirror` invalidation, as the runtime does.
    preview_set_mirror_disk_full(args) {
      if (typeof args.full !== "boolean") refuse("scoped_invalid_input");
      const disk = state.mirrorDisk;
      if (args.full && !disk.paused) disk.pauses += 1;
      disk.paused = args.full;
      context.invalidate({ kind: "mirror" });
      return null;
    },
    // Preview only (the console, a capture): what a mirrored Space holds, to show it at its limit.
    preview_set_mirror_held(args) {
      if (typeof args.spaceId !== "string" || !Number.isSafeInteger(args.heldBytes) || args.heldBytes < 0) refuse("scoped_invalid_input");
      state.mirrorHeld.set(args.spaceId, args.heldBytes);
      context.invalidate({ kind: "mirror" });
      return null;
    },
    // Explicit QA-only privacy control. Rendering this is not a signature/receipt proof.
    preview_set_contact_hidden(args) {
      const reader = presenceReader();
      if (args.readerAccountId !== reader.accountId || args.readerDeviceId !== reader.deviceId ||
          args.readerDeviceGeneration !== reader.deviceGeneration || typeof args.hidden !== "boolean") {
        refuse("scoped_invalid_input");
      }
      const accepted = reader.contacts.find((contact) => contact.accountId === args.accountId && contact.state === "accepted");
      if (accepted === undefined || accepted.accountId === reader.accountId) refuse("scoped_rejected");
      if (args.hidden) {
        if (!hiddenContacts.has(args.accountId) && hiddenContacts.size >= 1024) refuse("scoped_rejected");
        hiddenContacts.set(args.accountId, true);
      } else hiddenContacts.delete(args.accountId);
      return null;
    },
    scoped_space_presence(args) {
      const space = context.memberSpace(args.spaceId);
      const local = context.localAccountId();
      // Asked for a voice channel, only the people in it now, as the backend answers a call.
      const people = args.channelId === undefined ? null
        : (context.channel(space, args.channelId).participants ?? []).map((row) => row.accountId);
      const members = people === null ? space.members
        : space.members.filter((member) => people.includes(member.accountId));
      return {
        members: members.map((member) => {
          const row=spacePresenceMember(space,member,local,state.voice);
          if (member.accountId === local && state.activitySettings.enabled && state.activityStatus !== null) {
            row.activity = state.activityStatus;
          }
          const scripted=space.presence?.people?.[member.accountId];
          const peerMirror=scripted === undefined ? member.mirror===true : scripted.mirror===true;
          // The hint counts only from a member who may mirror the Space now.
          const mirror=row.online&&mayMirror(space,member.accountId)&&(member.accountId===local ? state.presence.shareStatus&&state.mirroredSpaces.has(space.spaceId) : peerMirror);
          return mirror ? {...row,mirror:true} : row;
        }),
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
        ...(args.mirror === true ? { mirror:true } : {}),
        ...(Number.isFinite(args.seenMinutes) && args.seenMinutes >= 0 ? { seenMinutes: args.seenMinutes } : {}),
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
    // Owner-approved activity status (2026-11-30). Preview-only rows are
    // fixture values, never signed observations.
    get_activity_settings() {
      return { ...state.activitySettings };
    },
    set_activity_settings(args) {
      const settings = args.settings;
      if (settings === null || typeof settings !== "object" || typeof settings.enabled !== "boolean" ||
          !["everyone", "friends", "spaces"].includes(settings.shareWith) ||
          typeof settings.shareMusic !== "boolean" || !Array.isArray(settings.spaceIds) ||
          !Array.isArray(settings.hiddenApps) || !Array.isArray(settings.customApps)) {
        refuse("activity_settings_unavailable");
      }
      state.activitySettings = {
        enabled: settings.enabled,
        shareWith: settings.shareWith,
        spaceIds: settings.spaceIds,
        hiddenApps: settings.hiddenApps,
        shareMusic: settings.shareMusic,
        customApps: settings.customApps,
      };
      if (!state.activitySettings.enabled) state.activityStatus = null;
      return { ...state.activitySettings };
    },
    activity_status() {
      return activityStatusView();
    },
    activity_status_tick() {
      const preview = state.activitySettings.enabled
        ? { kind: "playing", name: "Counter-Strike 2", startedAtMs: Date.now() - 42 * 60_000 }
        : undefined;
      state.activityStatus = preview ?? null;
      return activityStatusView();
    },
    activity_status_stop() {
      state.activityStatus = null;
      return null;
    },
    activity_catalog() {
      return [
        { key: "game.cs2", name: "Counter-Strike 2", kind: "playing" },
        { key: "app.vscode", name: "Visual Studio Code", kind: "using" },
      ];
    },
    friend_request_sources() {
      return { ...state.friendRequestSources };
    },
    set_friend_request_sources(args) {
      const sources = args.sources ?? {};
      if (typeof sources.withCode !== "boolean" || typeof sources.fromSpaces !== "boolean") {
        refuse("friend_request_setting_unavailable");
      }
      state.friendRequestSources = { withCode: sources.withCode, fromSpaces: sources.fromSpaces };
      return { ...state.friendRequestSources };
    },
    scoped_set_typing(args) {
      const space = context.memberSpace(args.spaceId);
      const channel = context.channel(space, args.channelId);
      if (channel.channelType !== "text" && channel.channelType !== "forum") refuse("scoped_rejected");
      if (channelModeFor(space, channel, context.localAccountId()) !== "read_write") {
        refuse("scoped_rejected");
      }
      context.requirePermission(space, "send_message");
      // Typing inside a thread names the thread, which must exist in the channel.
      if (args.thread !== undefined && !(channel.threads ?? []).some((thread) => thread.anchor === args.thread)) {
        refuse("scoped_not_found");
      }
      if (typeof args.typing !== "boolean") refuse("scoped_invalid_input");
      // A real backend fans this out to the Space's other devices; this
      // device never echoes its own typing back to itself, and the preview
      // has no second local account to show it to.
      return null;
    },
    // A view opened after the typing event read the held typists here.
    scoped_channel_typers(args) {
      const script = TYPING_SCRIPTS[context.world.scenario];
      const held =
        script?.held === true && script.spaceId === args.spaceId && script.channelId === args.channelId;
      // A thread's typers are its own: the scripted typist writes in the channel.
      return {
        spaceId: args.spaceId,
        channelId: args.channelId,
        ...(args.thread === undefined ? {} : { thread: args.thread }),
        accountIds: held && args.thread === undefined ? [...script.typistAccountIds] : [],
      };
    },
  };
}

/**
 * `tick()` advances a scripted world's typists by one shared voice-tick
 * frame (a held script types throughout); every other world (including a
 * mockup with no typist of its own) is a no-op, so its screenshots never
 * change on their own (the owner's brief for wave 3).
 */
export function typingScript(context) {
  let frame = 0;
  let wasTyping = false;
  return {
    tick() {
      const script = TYPING_SCRIPTS[context.world.scenario];
      if (script === undefined) return;
      const typing = script.held === true || frame % SCRIPT_LENGTH < SCRIPT_ON_FRAMES;
      frame += 1;
      if (typing === wasTyping) return;
      wasTyping = typing;
      context.emit(TYPING_CHANGED_EVENT, {
        spaceId: script.spaceId,
        channelId: script.channelId,
        accountIds: typing ? [...script.typistAccountIds] : [],
      });
    },
  };
}
