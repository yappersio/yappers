// Shared plumbing for the scoped preview backend's command modules: the
// mutable state, fresh ids, typed refusals, the lookups every command guards
// with, and the events the frontend listens to.

import { LOCAL_ACCOUNT_ID, LOCAL_DEVICE_ID } from "./fixtures/people.mjs";
import { hexId } from "./ids.mjs";
import { findMember, permissionsOf } from "./scoped-state.mjs";

const STATE_CHANGED_EVENT = "app-state-changed";
export const VOICE_CHANGED_EVENT = "scoped-voice-changed";
export const VOICE_SPEAKING_EVENT = "scoped-voice-speaking";

/** A refusal the way every command rejects: `{ code }`, one of the closed scoped codes. */
export function refuse(code) {
  throw { code };
}

/** `ROOM_CHANNEL_NAME_BYTES`: a Space, channel, category or role name is at most this many UTF-8 bytes. */
const NAME_MAX_BYTES = 100;

export function assertName(value) {
  if (
    typeof value !== "string" ||
    value.length === 0 ||
    value.trim() !== value ||
    /\p{Cc}/u.test(value) ||
    new TextEncoder().encode(value).byteLength > NAME_MAX_BYTES
  ) {
    refuse("scoped_invalid_input");
  }
}

export const scope = {
  spaceList: () => ({ kind: "spaceList" }),
  space: (spaceId) => ({ kind: "space", spaceId }),
  channel: (spaceId, channelId) => ({ kind: "spaceChannel", spaceId, channelId }),
  /** A message of another account first arrived in a followed thread, or mentions the reader. */
  thread: (spaceId, channelId, thread, mention = false) => ({
    kind: "spaceThread", spaceId, channelId, thread, ...(mention ? { mention: true } : {}),
  }),
  spacePresence: (spaceId) => ({ kind: "spacePresence", spaceId }),
};

/**
 * `world` is what `buildPreviewWorld` built; `host` is what the mock hands a
 * fallback backend: `emit(event, payload)`, the snapshot's `revision()`, the
 * ready account's `accountId()`/`deviceId()` (or `null`), and, in a browser,
 * `schedule(callback, delayMs)` for the few effects that land later (a
 * delivery tick, voice links connecting). Without `schedule` they land at once.
 */
export function createScopedContext(world, host) {
  let idCounter = 0;
  const state = {
    spaces: structuredClone(world.spaces),
    voice: structuredClone(world.voice),
    mailbox: structuredClone(world.mailbox),
    relays: structuredClone(world.relays),
    selections: new Map(),
    joinableSpace: world.joinableSpace,
    // The `syncing-space` scenario's placeholder rows (scenarios.mjs); every
    // other world starts with none. Per-device, not per-Space, so it lives
    // next to `voice`/`mailbox` rather than inside a `space` record.
    syncing: structuredClone(world.syncingSpaces ?? []),
    presence: { shareStatus: true, typingIndicators: true },
    // Owner-approved activity status (2026-11-30): off by default; the
    // `activity-status` world turns it on so its Settings and member rows
    // can be shot.
    activitySettings: {
      enabled: world.scenario === "activity-status",
      shareWith: "everyone",
      spaceIds: [],
      hiddenApps: [],
      shareMusic: true,
      customApps: [],
    },
    activityStatus: null,
    // Backlog item 7h: who may send friend requests, both on by default.
    friendRequestSources: { withCode: true, fromSpaces: true },
    mirroredSpaces: new Set(),
    // Each mirrored Space's storage limit in bytes (null: unlimited), and what it holds when a
    // capture set it; otherwise the deterministic 1.2 GiB.
    mirrorLimits: new Map(),
    mirrorHeld: new Map(),
    // Whether a nearly full disk pauses mirror fetching, and how often it did.
    mirrorDisk: { paused: false, pauses: 0 },
    // #170: Spaces where this admin device chose to wake sleeping members
    // without mirroring them.
    spaceWakers: new Set(),
  };

  const context = {
    world,
    state,
    offline: world.offline,
    localAccountId: () => host.accountId() ?? LOCAL_ACCOUNT_ID,
    localDeviceId: () => host.deviceId() ?? LOCAL_DEVICE_ID,
    nextId(kind) {
      idCounter += 1;
      return hexId(`preview:${kind}:${idCounter}`);
    },
    later(callback, delayMs) {
      if (host.schedule === undefined) {
        callback();
      } else {
        host.schedule(callback, delayMs);
      }
    },
    emit(event, payload) {
      host.emit(event, payload);
    },
    invalidate(...scopes) {
      host.emit(STATE_CHANGED_EVENT, {
        revision: host.revision(),
        accountId: host.accountId(),
        sessionId: 1,
        full: false,
        fullCause: null,
        scopes,
      });
    },
    /** The Space `spaceId` names, refusing one this device does not know. */
    space(spaceId) {
      const space = state.spaces.find((candidate) => candidate.spaceId === spaceId);
      if (space === undefined) refuse("scoped_not_found");
      return space;
    },
    /** The Space `spaceId` names, refusing unless the local account is a member of it. */
    memberSpace(spaceId) {
      const space = context.space(spaceId);
      if (findMember(space, context.localAccountId()) === null) refuse("scoped_not_member");
      return space;
    },
    requirePermission(space, permission) {
      if (!permissionsOf(space, context.localAccountId()).includes(permission)) {
        refuse("scoped_rejected");
      }
    },
    requireOwner(space) {
      if (space.ownerAccountId !== context.localAccountId()) refuse("scoped_rejected");
    },
    channel(space, channelId) {
      const channel = space.channels.find((candidate) => candidate.channelId === channelId);
      if (channel === undefined) refuse("scoped_not_found");
      return channel;
    },
  };
  return context;
}
