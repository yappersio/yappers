// Preview scenarios: each names a variant of the fixtures (`?scenario=`) and
// builds the "world" every preview backend reads -- the app snapshot, the
// direct-message histories and activity for the existing commands, and the
// scoped Spaces, voice, mailbox and relay state for the scoped backend.

import {
  DIRECT_MESSAGES,
  previewActivity,
  previewContentSettings,
  previewProviderActivity,
} from "./fixtures/direct.mjs";
import {
  LOCAL_ACCOUNT_ID,
  LOCAL_DEVICE_ID,
  LOCAL_ENDPOINT_ID,
  LOCAL_KEY,
  previewContacts,
  previewDevices,
  previewProfile,
} from "./fixtures/people.mjs";
import { BOOK_CLUB, DEFAULT_SPACES, SUNDAY_HIKES } from "./fixtures/spaces.mjs";
import { accountId, channelId, minutesAgo, spaceId } from "./ids.mjs";
import { OPERATOR_MAILBOX_ENDPOINT_ID } from "./mailbox-backend.mjs";
import { buildSpaceState, participantRecord } from "./scoped-state.mjs";

export const PREVIEW_SCENARIOS = {
  default: "Connected account with five busy Spaces, friends and direct messages",
  "voice-connected": "Like default, with this device in Tokyo Crew's Lounge voice channel",
  empty: "A new account: no Spaces, no friends, no messages",
  "new-space": "One freshly created Space with no messages yet",
  loading: "Like default, but every read answers after a long delay",
  error: "Like default, but scoped reads fail with typed error codes",
  onboarding: "No account yet: the onboarding flow",
  offline: "Like default, with the network down and the mailbox degraded",
  startup: "The app snapshot never answers: the startup screen",
};

export const PREVIEW_SCENARIO_NAMES = Object.keys(PREVIEW_SCENARIOS);

/** `name` when it names a scenario, else `default`. */
export function resolvePreviewScenario(name) {
  return typeof name === "string" && Object.hasOwn(PREVIEW_SCENARIOS, name) ? name : "default";
}

/** How long every read waits in the `loading` scenario unless `?delay=` says otherwise. */
const LOADING_DELAY_MS = 30_000;

/** The typed code each scoped read fails with in the `error` scenario; the Space list itself answers so a Space can be opened. */
const SCOPED_READ_FAILURES = {
  scoped_space_channels: "scoped_storage_unavailable",
  scoped_channel_messages: "scoped_internal",
  scoped_space_members: "scoped_not_member",
  scoped_space_roles: "scoped_rejected",
  scoped_space_moderation: "scoped_rejected",
  scoped_pending_join_requests: "scoped_rejected",
  scoped_channel_access: "scoped_no_channel_access",
  scoped_history_policy: "scoped_not_found",
  scoped_join_policy: "scoped_not_found",
  scoped_search_messages: "scoped_storage_unavailable",
  scoped_space_avatar_image: "scoped_not_found",
  scoped_voice_participants: "scoped_network_unavailable",
  scoped_voice_devices: "scoped_audio_unavailable",
  mailbox_settings: "mailbox_settings_unavailable",
};

function spacesRoute(spaceKey, channelKey) {
  return `/spaces/${spaceId(spaceKey)}/channels/${channelId(spaceKey, channelKey)}`;
}

function readySnapshot({ empty, offline }) {
  const devices = previewDevices();
  return {
    revision: 12,
    backend: {
      storeOpen: true,
      schemaVersion: 20,
      supportedSchemaVersion: 20,
      contentStorageDegraded: false,
      network: { state: offline ? "error" : "ready" },
      mailbox: { state: offline ? "degraded" : "ready" },
    },
    account: {
      state: "ready",
      accountId: LOCAL_ACCOUNT_ID,
      deviceId: LOCAL_DEVICE_ID,
      deviceGeneration: 1,
      profile: previewProfile(),
      friendInvite: "hub1-preview-friend-code-deniz",
      contacts: empty ? [] : previewContacts(),
      devices: empty
        ? { manifestId: devices.manifestId, items: devices.items.slice(0, 1) }
        : devices,
      isAdmin: true,
      backupPending: false,
    },
  };
}

function onboardingSnapshot() {
  return {
    revision: 1,
    backend: {
      storeOpen: true,
      schemaVersion: 20,
      supportedSchemaVersion: 20,
      contentStorageDegraded: false,
      network: { state: "waiting_for_account" },
      mailbox: { state: "disabled" },
    },
    account: { state: "uninitialized", pairing: null },
  };
}

function mailboxFor({ offline, onboarding }) {
  if (onboarding) {
    return {
      choice: "operator",
      customRoute: null,
      operatorAvailable: false,
      effective: null,
      effectiveEndpointId: null,
      fallbackReason: null,
      graceEndsAtMs: null,
    };
  }
  return {
    choice: "operator",
    customRoute: null,
    operatorAvailable: !offline,
    effective: offline ? "this_device" : "operator",
    effectiveEndpointId: offline ? LOCAL_ENDPOINT_ID : OPERATOR_MAILBOX_ENDPOINT_ID,
    fallbackReason: offline ? "operator_unavailable" : null,
    graceEndsAtMs: null,
  };
}

/** The relay settings: the default relays, in use unless the network is down. */
function relaysFor({ offline, onboarding }) {
  return {
    choice: "default",
    urls: [],
    status: { kind: offline || onboarding ? "off" : "default", home: null, seq: 1 },
    applies: true,
  };
}

function directMessagesFor(empty) {
  if (empty) return {};
  return Object.fromEntries(
    Object.entries(DIRECT_MESSAGES).map(([peerKey, history]) => [
      accountId(peerKey),
      structuredClone(history),
    ]),
  );
}

/**
 * Everything the preview backends start from for `scenario`. `options.delayMs`
 * (from `?delay=`) delays every read in any scenario; `loading` defaults it
 * to `LOADING_DELAY_MS`.
 */
export function buildPreviewWorld(scenario, options = {}) {
  const empty = scenario === "empty" || scenario === "onboarding";
  const offline = scenario === "offline";
  const onboarding = scenario === "onboarding";
  const spaceSpecs = empty ? [] : scenario === "new-space" ? [SUNDAY_HIKES] : DEFAULT_SPACES;
  const spaces = spaceSpecs.map((spec) => buildSpaceState(spec, LOCAL_KEY));
  const voice = {
    channel: null,
    pushToTalk: false,
    transmitHeld: false,
    inputDeviceId: null,
    outputDeviceId: null,
  };
  if (scenario === "voice-connected") {
    const tokyo = spaces.find((space) => space.spaceId === spaceId("tokyo"));
    const loungeId = channelId("tokyo", "lounge");
    const lounge = tokyo.channels.find((channel) => channel.channelId === loungeId);
    lounge.participants.push(participantRecord(LOCAL_KEY, minutesAgo(6), {}));
    voice.channel = {
      spaceId: tokyo.spaceId,
      channelId: lounge.channelId,
      muted: false,
      deafened: false,
    };
  }
  const defaultRoutes = {
    "voice-connected": spacesRoute("tokyo", "general"),
    "new-space": spacesRoute("sunday-hikes", "general"),
    loading: spacesRoute("tokyo", "general"),
    error: spacesRoute("tokyo", "general"),
    empty: "/spaces",
  };
  return {
    scenario,
    defaultRoute: defaultRoutes[scenario] ?? null,
    delayMs: options.delayMs ?? (scenario === "loading" ? LOADING_DELAY_MS : 0),
    holdSnapshot: scenario === "startup",
    handoffMode: onboarding ? "play" : "skip",
    offline,
    failures: scenario === "error" ? { ...SCOPED_READ_FAILURES } : {},
    localKey: LOCAL_KEY,
    snapshot: onboarding ? onboardingSnapshot() : readySnapshot({ empty, offline }),
    activity: empty ? [] : previewActivity(),
    providerActivity: empty ? [] : previewProviderActivity(),
    contentSettings: previewContentSettings(),
    directMessages: directMessagesFor(empty),
    spaces,
    joinableSpace: BOOK_CLUB,
    voice,
    mailbox: mailboxFor({ offline, onboarding }),
    relays: relaysFor({ offline, onboarding }),
  };
}
