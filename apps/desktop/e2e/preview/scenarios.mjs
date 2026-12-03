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
  previewPhotos,
  previewProfile,
} from "./fixtures/people.mjs";
import { CROWD_PEOPLE, CROWD_SPACES } from "./fixtures/crowd.mjs";
import { dmCallWorldFor } from "./fixtures/dm-calls.mjs";
import { FIFTY_CONTACTS, linkMapSpaces } from "./fixtures/link-maps.mjs";
import { screenShareWorldFor } from "./fixtures/screen-share.mjs";
import { MESSAGE_LAB_CHANNEL, withMessageLab, withMessageLabDm } from "./fixtures/message-body.mjs";
import { withGifs, withGifsDm } from "./fixtures/gifs.mjs";
import { MOCKUP_EXPERIENCES } from "./fixtures/mockups.mjs";
import { MAILBOX_RECOVERY_SCENARIOS, mailboxRecoveryFieldsFor } from "./fixtures/mailbox-recovery.mjs";
import { accountsFor } from "./fixtures/accounts.mjs";
import { BOOK_CLUB, DEFAULT_SPACES, SUNDAY_HIKES } from "./fixtures/spaces.mjs";
import { BASE_TIME_MS, accountId, channelId, hexId, minutesAgo, spaceId } from "./ids.mjs";
import { PREVIEW_MAILBOX_SOURCE, mailboxConfiguration } from "./mailbox-backend.mjs";
import { GALLERY_SCENARIOS } from "./scenarios/gallery.mjs";
import { MOCKUPS_SCENARIOS } from "./scenarios/mockups.mjs";
import { SHELL_SCENARIOS } from "./scenarios/shell.mjs";
import { PORTALS_SCENARIOS } from "./scenarios/portals.mjs";
import { SPACES_SCENARIOS } from "./scenarios/spaces.mjs";
import { POLLS_SCENARIOS } from "./scenarios/polls.mjs";
import { SPACES_ADMIN_SCENARIOS } from "./scenarios/spaces-admin.mjs";
import { REPORTING_SCENARIOS } from "./scenarios/reporting.mjs";
import { VOICE_SCENARIOS } from "./scenarios/voice.mjs";
import { SOUNDBOARD_SCENARIOS } from "./scenarios/soundboard.mjs";
import { MESSAGES_SCENARIOS } from "./scenarios/messages.mjs";
import { PEOPLE_HOME_SCENARIOS } from "./scenarios/people-home.mjs";
import { DEVICES_ACTIVITY_SCENARIOS } from "./scenarios/devices-activity.mjs";
import { DM_CALLS_SCENARIOS } from "./scenarios/dm-calls.mjs";
import { SCREEN_SHARE_SCENARIOS } from "./scenarios/screen-share.mjs";
import { EXPRESSIONS_SCENARIOS } from "./scenarios/expressions.mjs";
import { SETTINGS_SCENARIOS } from "./scenarios/settings.mjs";
import { SYNC_STATUS_SCENARIOS } from "./scenarios/sync-status.mjs";
import { ONBOARDING_SCENARIOS } from "./scenarios/onboarding.mjs";
import { RECOVERY_SCENARIOS } from "./scenarios/recovery.mjs";
import { ACCOUNTS_SCENARIOS } from "./scenarios/accounts.mjs";
import { WEBXDC_SCENARIOS } from "./scenarios/webxdc.mjs";
import { buildSpaceState, participantRecord } from "./scoped-state.mjs";

export const PREVIEW_SCENARIOS = {
  ...MAILBOX_RECOVERY_SCENARIOS,
  default: "Connected account with five busy Spaces, friends and direct messages",
  gifs: "Like default, with a received GIF, a sticker and an unavailable GIF in Tokyo Crew's #general",
  "gifs-privacy": "Like gifs, in privacy mode: received GIFs wait for a tap and the picker asks before GIPHY",
  downloads: "Downloaded received and own files with long names",
  "startup-optimizing": "Startup storage optimization phase",
  "push-privacy": "Wake-up push follows the mobile privacy-mode default",
  "voice-connected": "Like default, with this device in Tokyo Crew's Lounge voice channel",
  "dock-200": "Two hundred Spaces for switcher event-cost checks",
  "dock-many": "Fifteen Spaces with the Workspace and connected voice fixtures",
  "content-people": "Twenty people for Lens avatar scene variety",
  "content-landmarks": "Twenty Spaces for skyline art variety at desktop and phone sizes",
  "voice-reconnecting": "Like voice-connected, but Aiko's link is retrying",
  "voice-paths": "Like voice-connected, with no link to Elif yet: self, direct, relayed and no-path tiles",
  "voice-ptt-transmitting": "Like voice-connected, with push-to-talk on and this device transmitting",
  "voice-storm": "Like voice-connected, with 24 other people in the Lounge for P3's and P5's storm checks",
  "space-update-required":
    "Like default, but Tokyo Crew holds governance this build cannot apply: no management, a banner",
  "space-several-typing":
    "Like default, with four members typing in Tokyo Crew's #general: the typing line names none",
  "space-file-waiting":
    "Like default, with no holder of a file online: Aiko's itinerary and Kenji's menu in Tokyo Crew's #general wait for one, and every download waits",
  "dm-edited":
    "Like default, with two of Aiko's conversation's DMs edited (one each way): the (edited) marker",
  "dm-update-required":
    "Like default, with two of Aiko's DMs written by a newer Yappers: placeholder lines in her conversation",
  "voice-forwarded":
    "Like voice-storm, the call on forwarders (P-VOICE-FORWARDERS) and this device's connection struggling",
  empty: "A new account: no Spaces, no friends, no messages",
  "new-space": "One freshly created Space with no messages yet",
  "accounts-one": "One account on this device: the switcher shows only Add and Manage",
  "accounts-two": "Two accounts: the open one and Work",
  "accounts-five": "Five accounts: a push-waiting row, an attention row and a setup row",
  "accounts-switching": "Two accounts with the switch status to Work showing",
  "accounts-duplicate": "Two accounts, the open one failed with account_duplicate_on_device",
  "accounts-drain-timeout": "Two accounts, the open one failed with account_switch_drain_timeout",
  "accounts-onboarding-added": "An empty account added from Deniz: Back to Deniz on the first step",
  "accounts-picker": "Five accounts with no account open: the startup picker with badges and one marked account",
  "accounts-mobile-banner": "Five accounts, with Mert's routed wake waiting: the phone banner",
  loading: "Like default, but every read answers after a long delay",
  error: "Like default, but scoped reads fail with typed error codes",
  onboarding: "No account yet: the onboarding flow",
  "onboarding-ready": "A ready account at the finalization step while the mailbox signup solves work",
  "mailbox-signup": "Like default, while the mailbox signup solves a 12-bit offer",
  "mailbox-signup-busy": "Like default, while the mailbox signup solves a 16-bit offer",
  offline: "Like default, with the network down and the mailbox degraded",
  "network-starting": "Like default, with the network still starting: short codes wait for it",
  "network-cold-start": "Like default, from a cold start: the first snapshot says stopped, the network runs after 5 s",
  startup: "The app snapshot never answers: the startup screen",
  "syncing-space": "Like default, with three Spaces still being fetched: syncing, waiting, could not sync",
  "link-map-mixed": "Like default, with Tokyo Crew's presence scripted: three direct sessions, one relayed, one member online without one",
  "link-map-alone": "Like default, with nobody but this device reachable in Tokyo Crew",
  "link-map-crowd": "Like default, plus Fifty Friends: 50 members, 16 with a live session, 18 more online, long and international names",
  "link-map-voice": "Like voice-connected, with this account's laptop in the Lounge too, through a relay",
  "activity-status":
    "Like default, with activity sharing on and one member each playing, listening and in an app",
  "dm-video-header": "Direct conversation with voice and video call actions",
  "dm-video-incoming": "Incoming video call",
  "dm-video-missed": "Missed video call in the notification panel",
  "dm-call-incoming": "Like default, with Aiko ringing this device (the incoming call card)",
  "dm-call-incoming-in-voice": "Like voice-connected, with Aiko ringing this device (accepting leaves the Lounge)",
  "dm-call-ringing-out": "Like default, with this device calling Aiko (calling, then ringing)",
  "dm-call-permission-caller": "Like default, with the call asking for the microphone before it rings",
  "dm-call-permission-callee": "Like dm-call-incoming, with accepting asking for the microphone first",
  "dm-call-native-permission": "Like dm-call-in-call, with the lock-screen answer asking for the microphone",
  "dm-call-native-denied": "Like dm-call-in-call, with the lock-screen answer's microphone refused",
  "dm-call-in-call": "Like default, with this device four minutes into a call with Aiko",
  "dm-call-log": "Like default, with the calls this device kept with Aiko in her conversation",
  "screen-share-away": "Like default, with Aiko sharing her screen in Tokyo Crew's Lounge (the LIVE badge in the channel list)",
  "screen-share-voice": "Like voice-connected, with Aiko sharing her screen in the Lounge: Watch, and this device's own share to try",
  "screen-share-privacy": "Like voice-connected, in privacy mode: the Go Live modal offers 720p and 1080p at 30 fps at most",
  "screen-share-unsupported": "Like voice-connected, on a device that cannot capture the screen: no Share screen anywhere",
  "screen-share-native": "Like screen-share-voice, on a Mac: Rust captures, the system's picker chooses, no local preview",
  "screen-share-native-picker": "Like screen-share-voice, on Windows: Rust captures, the app's own picker lists the screens and windows",
  "screen-share-native-denied": "Like screen-share-native, with Screen Recording not allowed: Go live says where to allow it",
  "screen-share-dm": "Like dm-call-in-call, with Aiko sharing her screen in the call",
  "server-in-use":
    "Like default, with a self-hosted server's relay, pkarr relay and mailbox in use: the Relays settings",
  "server-down":
    "Like server-in-use, with the server down: the relays fell back and its mailbox does not answer",
  "message-body": "Like default, with a message-lab channel in Tokyo Crew and Aiko's conversation full of formatted text, links, cards and replies",
  "space-relays-privacy":
    "Like default, in privacy mode: a Space's relays offer the trust switch with its one-line hint (R7-4)",
  "space-relays-changed":
    "Like space-relays-privacy, with Film Club's relay changed since this device trusted it: the switch is off and says so",
  "ownership-offer-owner":
    "Like default, with Istanbul offered to Mert: the owner's waiting row and Withdraw",
  "ownership-offer-heir":
    "Like default, with Aiko offering Tokyo Crew to Deniz: the heir's notice, Accept and Decline",
  "ownership-accepted":
    "Like ownership-offer-heir after Deniz accepts: Tokyo Crew belongs to Deniz and the offer is gone",
  "ownership-declined":
    "Like ownership-offer-heir after Deniz declines: the offer is gone and Aiko stays owner",
  "sync-status-idle": "The logo's sync status while everything is up to date",
  "sync-status-syncing": "The logo's sync status while this account and two Spaces catch up",
  "sync-status-offline": "The logo's sync status while offline and retrying",
  "sync-status-uploading": "The logo's sync status through Yappers servers with files moving",
  "sync-status-call": "The logo's sync status during a call with three people",
  "sync-status-hover": "A hover preview of the logo's sync status, without pinning it",
  "sync-status-open-downloads": "The sync status's Files row opening the existing Downloads view",
};

export const PREVIEW_SCENARIO_NAMES = Object.keys(PREVIEW_SCENARIOS);

/** `name` when it names a scenario, else `default`. */
export function resolvePreviewScenario(name) {
  return typeof name === "string" && Object.hasOwn(PREVIEW_SCENARIOS, name) ? name : "default";
}

/** The `space-file-waiting` scenario's files that wait for a holder. */
const WAITING_FILES = new Set(["kamakura-itinerary.pdf", "izakaya-menu.png"]);

/** How long every read waits in the `loading` scenario unless `?delay=` says otherwise. */
const LOADING_DELAY_MS = 30_000;

/** When the `network-cold-start` scenario's network runs (C27). */
const NETWORK_COLD_START_MS = 5_000;

/** The typed code each scoped read fails with in the `error` scenario; the Space list itself answers so a Space can be opened. */
const SCOPED_READ_FAILURES = {
  scoped_space_channels: "scoped_storage_unavailable",
  scoped_channel_messages: "scoped_internal",
  scoped_channel_messages_around: "scoped_internal",
  scoped_space_members_page: "scoped_not_member",
  scoped_space_roles: "scoped_rejected",
  scoped_space_moderation: "scoped_rejected",
  scoped_pending_join_requests: "scoped_rejected",
  scoped_channel_access: "scoped_no_channel_access",
  scoped_channel_permissions: "scoped_no_channel_access",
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

/**
 * The `syncing-space` scenario's three placeholder rows (`ScopedSpaceListResponse.syncing`,
 * 0.0.1 test #75): one still connecting with no name from a backup, one waiting for an online
 * member, and one no member served for over a day. The last two carry the names their backup
 * gave them.
 */
const SYNCING_PLACEHOLDERS = [
  { spaceId: spaceId("syncing-connecting"), name: null, sinceMs: minutesAgo(2), state: "connecting",
    lastAttemptMs: minutesAgo(0), knownMembers: 1 },
  { spaceId: spaceId("syncing-no-peer"), name: "Old Crew", sinceMs: minutesAgo(180),
    state: "noPeerReachable", lastAttemptMs: minutesAgo(4), knownMembers: 2 },
  { spaceId: spaceId("syncing-unreachable"), name: "Film Archive", sinceMs: minutesAgo(60 * 24 * 40),
    state: "unreachable", lastAttemptMs: minutesAgo(60 * 26), knownMembers: 0 },
];

function readySnapshot({
  empty,
  offline,
  networkStarting = false,
  networkColdStart = false,
  contactsOverride = null,
  devicesOverride = null,
  displayNameOverride = null,
  mailboxRecoveryFields = {},
}) {
  const devices = previewDevices();
  const profile = offline ? { ...previewProfile(), status: "Offline" } : previewProfile();
  return {
    revision: 12,
    backend: {
      storeOpen: true,
      schemaVersion: 20,
      supportedSchemaVersion: 20,
      contentStorageDegraded: false,
      network: {
        state: offline ? "error" : networkColdStart ? "stopped" : networkStarting ? "starting" : "ready",
      },
    },
    account: {
      state: "ready",
      accountId: LOCAL_ACCOUNT_ID,
      deviceId: LOCAL_DEVICE_ID,
      deviceGeneration: 1,
      // The profile's status line matches the network it shows; a mockup
      // world's own local display name (fixtures/mockups.mjs's
      // `localDisplayName`) overrides the default fixtures' "Deniz Aydin" so
      // the shell's own name displays (settings, voice tile "you" label)
      // read the concept mockup's name for this device.
      profile: displayNameOverride !== null ? { ...profile, displayName: displayNameOverride } : profile,
      friendInvite: "hub1-preview-friend-code-deniz",
      // A mockup world's contacts are its own roster (fixtures/mockups.mjs),
      // not the default fixtures' -- a Space member who is nobody's contact
      // shows as an account id prefix (fixtures/people.mjs's own comment).
      contacts: contactsOverride ?? (empty ? [] : previewContacts()),
      // A mockup world's own devices are meaningless (none of the six concept
      // mockups have a Devices screen or name this account's laptop/phone),
      // and a non-empty list here is exactly what the shell's own Dock-into-
      // switcher reconcile (design-system 9.5) would scatter across a mockup
      // world's switcher as unwanted per-device icons -- so it reports none.
      devices:
        devicesOverride !== null
          ? { manifestId: devices.manifestId, items: devicesOverride }
          : empty
            ? { manifestId: devices.manifestId, items: devices.items.slice(0, 1) }
            : devices,
      isAdmin: true,
      backupPending: false,
      pairingApproval: null,
      pairingInvitation: null,
      ...mailboxRecoveryFields,
    },
  };
}

/** `scenario`'s mockup experience (`fixtures/mockups.mjs`), or `null` when `scenario` does not name one. */
function mockupExperienceFor(scenario) {
  if (!scenario.startsWith("mockup-")) return null;
  return MOCKUP_EXPERIENCES[scenario.slice("mockup-".length)] ?? null;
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
    },
    account: { state: "uninitialized", pairing: null },
  };
}

/** The self-hosted server of `server-in-use` and `server-down`. */
const PREVIEW_SERVER = {
  relay: "https://relay.example.org/",
  pkarr: "https://relay.example.org:8443/pkarr",
};

function mailboxFor({ onboarding, server, offline, serverDown, signup = null }) {
  const configuration = mailboxConfiguration(
    !onboarding,
    server ? [PREVIEW_MAILBOX_SOURCE] : [],
  );
  return {accountId:onboarding?null:LOCAL_ACCOUNT_ID,canChange:!onboarding,pendingDevices:0,
    choice:server?"custom":"operator",customSources:server?[structuredClone(PREVIEW_MAILBOX_SOURCE)]:null,
    operatorAvailable:!onboarding,...configuration,
    status: signup === null ? configuration.status : "setup_pending",
    deliveryHealth: offline || serverDown ? "unavailable" : onboarding || signup !== null ? "unknown" : "healthy",
    signup};
}

/** The relay settings: the default relays, in use unless the network is down; a server's, up or down. */
function relaysFor({ offline, onboarding, server, serverDown }) {
  if (server) {
    return {
      choice: "custom",
      urls: [PREVIEW_SERVER.relay],
      pkarr: PREVIEW_SERVER.pkarr,
      status: serverDown
        ? { kind: "fallen_back", home: "https://eu-1.relay.yappers.io/", seq: 1 }
        : { kind: "custom", home: PREVIEW_SERVER.relay, seq: 1 },
      applies: true,
    };
  }
  return {
    choice: "default",
    urls: [],
    pkarr: null,
    status: { kind: offline || onboarding ? "off" : "default", home: null, seq: 1 },
    applies: true,
  };
}

function directMessagesFor(empty, scenario) {
  if (empty) return {};
  if (scenario === "downloads") return { [accountId("aiko")]: { readThrough: 2, messages: [
    ["out", 20, "My copy", [{ file: "Sent by me.png", type: "image/png", bytes: 1200, state: "available" }]],
    ["in", 10, "Received", [{ file: "İstanbul  李小龍 — çok-uzun-dosya-adı-2026-arşiv-çalışması.png", type: "image/png", bytes: 3456789, state: "available" }]],
  ] } };
  return withGifsDm(
    scenario,
    withMessageLabDm(
      scenario,
      Object.fromEntries(
        Object.entries(DIRECT_MESSAGES).map(([peerKey, history]) => [
          accountId(peerKey),
          structuredClone(history),
        ]),
      ),
    ),
  );
}

/**
 * Everything the preview backends start from for `scenario`. `options.delayMs`
 * (from `?delay=`) delays every read in any scenario; `loading` defaults it
 * to `LOADING_DELAY_MS`. `options.crowd` adds the 30 Spaces of
 * `fixtures/crowd.mjs` (including the 500-member one) on top of whatever
 * `scenario` already has, for scale scenarios like `spaces-members-500`.
 * `options.voiceIdle` is a mockup world's own "not joined voice yet" moment
 * (`ScenarioCatalogueEntry`'s own field, `scenarios/mockups.mjs`).
 */
export function buildPreviewWorld(scenario, options = {}) {
  const empty = scenario === "empty" || scenario === "onboarding";
  const offline = scenario === "offline";
  const networkColdStart = scenario === "network-cold-start";
  const networkStarting = scenario === "network-starting" || networkColdStart;
  const onboarding = scenario === "onboarding" || scenario === "accounts-onboarding-added";
  const onboardingReady = scenario === "onboarding-ready";
  const signupBits = scenario === "mailbox-signup-busy"
    ? 16
    : scenario === "mailbox-signup" || onboardingReady
      ? 12
      : null;
  const mockup = mockupExperienceFor(scenario);
  const baseSpecs =
    mockup !== null ? mockup.spaces : empty ? [] : scenario === "new-space" ? [SUNDAY_HIKES] : DEFAULT_SPACES;
  const spaceSpecs =
    linkMapSpaces(scenario, baseSpecs) ?? withGifs(scenario, baseSpecs)
      ?? withMessageLab(scenario, baseSpecs) ?? baseSpecs;
  const crowdSpecs = scenario === "dock-200" || scenario === "dock-many" || scenario === "content-landmarks"
    ? Array.from({ length: scenario === "dock-200" ? 195 : scenario === "content-landmarks" ? 15 : 10 }, (_, index) => ({
    ...DEFAULT_SPACES[3], key: `dock-${index}`, name: CROWD_SPACES[index % CROWD_SPACES.length].name +
        (index < CROWD_SPACES.length ? "" : ` ${Math.floor(index / CROWD_SPACES.length) + 1}`),
  })) : options.crowd === true ? CROWD_SPACES : [];
  const spaces = [...spaceSpecs, ...crowdSpecs].map((spec) => buildSpaceState(spec, LOCAL_KEY));
  const voice = {
    channel: null,
    pushToTalk: false,
    transmitHeld: false,
    inputDeviceId: null,
    outputDeviceId: null,
  };
  if (
    scenario === "voice-connected" ||
    scenario === "dock-many" ||
    scenario === "voice-reconnecting" ||
    scenario === "voice-paths" ||
    scenario === "voice-ptt-transmitting" ||
    scenario === "voice-storm" ||
    scenario === "voice-forwarded" ||
    scenario === "link-map-voice" ||
    scenario === "dm-call-incoming-in-voice" ||
    scenario === "screen-share-voice" ||
    scenario === "screen-share-privacy" ||
    scenario === "screen-share-unsupported" ||
    scenario === "screen-share-native" ||
    scenario === "screen-share-native-picker" ||
    scenario === "screen-share-native-denied"
  ) {
    const tokyo = spaces.find((space) => space.spaceId === spaceId("tokyo"));
    const loungeId = channelId("tokyo", "lounge");
    const lounge = tokyo.channels.find((channel) => channel.channelId === loungeId);
    if (scenario === "voice-storm" || scenario === "voice-forwarded") {
      // 24 of crowd.mjs's 40 international names, joined at staggered times
      // (oldest first, like TOKYO_LOUNGE's own hand-written entries) with a
      // realistic mix of muted, deafened and relayed links, so `tick()`'s
      // `STORM_SPEAKING_FRAMES` (scoped-voice.mjs) has a real roster of more
      // than `STORM_OTHERS_THRESHOLD` to churn through once this device
      // joins below.
      lounge.participants = CROWD_PEOPLE.slice(0, 24).map(({ key }, index) =>
        participantRecord(key, minutesAgo(90 - index * 3), {
          muted: index % 5 === 0,
          deafened: index % 11 === 0,
          via: index % 4 === 3 ? "relayed" : "direct",
        }),
      );
    }
    lounge.participants.push(participantRecord(LOCAL_KEY, minutesAgo(6), {}));
    if (scenario === "link-map-voice") {
      // This account's laptop is in the call too, through a relay: the map draws it as the reader's own device.
      lounge.participants.push(
        participantRecord(LOCAL_KEY, minutesAgo(30), { via: "relayed", deviceKey: "deniz-laptop" }),
      );
    }
    voice.channel = {
      spaceId: tokyo.spaceId,
      channelId: lounge.channelId,
      muted: false,
      deafened: false,
    };
    if (scenario === "voice-reconnecting") {
      // Aiko's link to this device is mid-retry (scoped-voice.mjs's `linkFor`
      // reads this ad-hoc field): the voice tile P5 built shows this as
      // "reconnecting", not an error, while every other Lounge participant
      // reads normally connected.
      const aiko = lounge.participants.find((participant) => participant.accountId === accountId("aiko"));
      if (aiko !== undefined) aiko.retrying = "failed";
    } else if (scenario === "voice-paths") {
      // `linkFor` (scoped-voice.mjs) gives Elif no link: her tile has no path.
      const elif = lounge.participants.find((participant) => participant.accountId === accountId("elif"));
      if (elif !== undefined) elif.unlinked = true;
    } else if (scenario === "voice-ptt-transmitting") {
      voice.pushToTalk = true;
      voice.transmitHeld = true;
    } else if (scenario === "voice-forwarded") {
      voice.call = { forwarded: true, relayingFor: 0, notice: "struggling" };
    }
  } else if (mockup !== null) {
    // Every mockup-<exp>-chat catalogue entry sets `options.voiceIdle`
    // (scenarios/mockups.mjs): each of the six concepts' own #chat moment has
    // this device out of voice altogether -- its own voice channel showing
    // that moment's roster, not the later #voice moment's different, live
    // one (P3 and P5's visual reviews). `mockup.idleVoiceRoster`, when an
    // experience gives one, is that #chat-moment roster, replacing the
    // channel's usual connected one (`spec.voice` above); an experience
    // whose two rosters already agree (lens, pixel) gives none, and
    // `spec.voice`'s own roster stands unchanged either way -- only the
    // local device's own joining is what `voiceIdle` ever gates.
    const activeSpace = spaces.find((space) => space.spaceId === spaceId(mockup.activeSpaceKey));
    const voiceChannelId = channelId(mockup.activeSpaceKey, mockup.voiceChannelKey);
    const voiceChannel = activeSpace?.channels.find((channel) => channel.channelId === voiceChannelId);
    if (voiceChannel !== undefined && options.voiceIdle === true) {
      if (mockup.idleVoiceRoster !== undefined) {
        voiceChannel.participants = mockup.idleVoiceRoster.map(([personKey, sinceMinutes]) =>
          participantRecord(personKey, minutesAgo(sinceMinutes), {}),
        );
      }
      // The local device never joins here, so `voice.channel` stays `null`
      // -- no voice panel, matching every concept's own #chat moment.
    } else if (voiceChannel !== undefined) {
      // Every one of the six mockups starts its local viewer muted on
      // connecting (sky's own "deniz" `{muted: true, me: true}`; relay's
      // "emre" `{state: "muted", you: true}`; night's "arda" `'muted'`;
      // horizon's "emre" `"m"`; pixel's "deniz" `{muted: true, conn: "This
      // device"}`; lens's own `#voice` boot sets `muted: true`), never
      // deafened. `localSinceMinutes` is each mockup's own "how long has
      // this device been connected" reading (fixtures/mockups.mjs), not the
      // arbitrary default every other mockup field falls back to.
      voiceChannel.participants.push(
        participantRecord(LOCAL_KEY, minutesAgo(mockup.localSinceMinutes ?? 2), { muted: true }),
      );
      voice.channel = {
        spaceId: activeSpace.spaceId,
        channelId: voiceChannel.channelId,
        muted: true,
        deafened: false,
      };
      // Night is the only mockup whose local viewer shows push-to-talk on
      // (its own voice tile's "PTT V" pill); Lens is the only one that names
      // a specific input device (its own device picker). Both default to
      // the base `voice` object's own off/null so the other four mockups are
      // unaffected.
      voice.pushToTalk = mockup.localPushToTalk ?? false;
      voice.inputDeviceId = mockup.localInputDeviceId ?? null;
    }
    // Every concept draws its #chat mid-conversation: the channel's older
    // history exists but is not loaded, so no channel start block shows
    // (the block belongs at the true top of a history only).
    const chatChannelId = channelId(mockup.activeSpaceKey, mockup.chatChannelKey);
    const chatChannel = activeSpace?.channels.find((channel) => channel.channelId === chatChannelId);
    if (chatChannel !== undefined) chatChannel.olderUnloaded = true;
  }
  if (scenario === "space-update-required") {
    const tokyo = spaces.find((space) => space.spaceId === spaceId("tokyo"));
    if (tokyo !== undefined) tokyo.updateRequired = true;
  }
  // ADR 0063: an open offer from each side, and the settled state after accepting or declining.
  if (scenario.startsWith("ownership-")) {
    const tokyo = spaces.find((space) => space.spaceId === spaceId("tokyo"));
    const istanbul = spaces.find((space) => space.spaceId === spaceId("istanbul"));
    if (scenario === "ownership-offer-owner" && istanbul !== undefined) {
      istanbul.ownershipOffers.push({
        offerId: hexId("ownership-offer:istanbul:mert"),
        offeringAccountId: accountId("deniz"),
        heirAccountId: accountId("mert"),
      });
    }
    if (tokyo !== undefined && scenario !== "ownership-offer-owner") {
      if (scenario !== "ownership-declined") {
        tokyo.ownershipOffers.push({
          offerId: hexId("ownership-offer:tokyo:deniz"),
          offeringAccountId: accountId("aiko"),
          heirAccountId: accountId("deniz"),
        });
      }
      if (scenario === "ownership-accepted") {
        tokyo.ownershipOffers = [];
        tokyo.ownerAccountId = accountId("deniz");
        const deniz = tokyo.members.find((member) => member.accountId === accountId("deniz"));
        if (deniz !== undefined) deniz.isAdmin = true;
      }
    }
  }
  // R7-4: this device trusted Film Club's earlier relay; the Space pins another one now.
  if (scenario === "space-relays-changed") {
    const filmClub = spaces.find((space) => space.spaceId === spaceId("film-club"));
    if (filmClub !== undefined) filmClub.trustedRelays = ["https://Old-Relay.Example.org"];
  }
  // No holder of a Space file is online: the itinerary and the menu already wait for one.
  const holdersOffline = scenario === "space-file-waiting";
  if (holdersOffline) {
    const tokyo = spaces.find((space) => space.spaceId === spaceId("tokyo"));
    const general = tokyo?.channels.find((channel) => channel.channelId === channelId("tokyo", "general"));
    for (const message of general?.messages ?? []) {
      if (message.content.kind !== "available") continue;
      for (const attachment of message.content.attachments) {
        if (WAITING_FILES.has(attachment.fileName)) attachment.state = "waiting";
      }
    }
  }
  const defaultRoutes = {
    "voice-connected": spacesRoute("tokyo", "general"),
    "voice-reconnecting": spacesRoute("tokyo", "general"),
    "voice-paths": spacesRoute("tokyo", "general"),
    "voice-ptt-transmitting": spacesRoute("tokyo", "general"),
    "voice-storm": spacesRoute("tokyo", "general"),
    "voice-forwarded": spacesRoute("tokyo", "general"),
    "space-update-required": spacesRoute("tokyo", "general"),
    "ownership-offer-owner": `/spaces/${spaceId("istanbul")}`,
    "ownership-offer-heir": spacesRoute("tokyo", "general"),
    "ownership-accepted": spacesRoute("tokyo", "general"),
    "ownership-declined": spacesRoute("tokyo", "general"),
    "space-several-typing": spacesRoute("tokyo", "general"),
    "space-file-waiting": spacesRoute("tokyo", "general"),
    "screen-share-away": spacesRoute("tokyo", "general"),
    "screen-share-voice": spacesRoute("tokyo", "lounge"),
    "screen-share-privacy": spacesRoute("tokyo", "lounge"),
    "screen-share-unsupported": spacesRoute("tokyo", "lounge"),
    "screen-share-native": spacesRoute("tokyo", "lounge"),
    "screen-share-native-denied": spacesRoute("tokyo", "lounge"),
    "link-map-mixed": spacesRoute("tokyo", "general"),
    "link-map-alone": spacesRoute("tokyo", "general"),
    "link-map-voice": spacesRoute("tokyo", "general"),
    "message-body": spacesRoute("tokyo", MESSAGE_LAB_CHANNEL.key),
    "link-map-crowd": spacesRoute("link-map-fifty", "general"),
    "new-space": spacesRoute("sunday-hikes", "general"),
    loading: spacesRoute("tokyo", "general"),
    error: spacesRoute("tokyo", "general"),
    empty: "/spaces",
    "syncing-space": "/spaces",
    "network-starting": "/home",
    "network-cold-start": "/home",
    "server-in-use": "/settings/network",
    "server-down": "/settings/network",
  };
  const server = scenario === "server-in-use" || scenario === "server-down";
  const serverDown = scenario === "server-down";
  return {
    scenario,
    defaultRoute: defaultRoutes[scenario] ?? null,
    delayMs: options.delayMs ?? (scenario === "loading" ? LOADING_DELAY_MS : 0),
    holdSnapshot: scenario === "startup" || scenario === "startup-optimizing",
    handoffMode: onboarding || onboardingReady ? "play" : "skip",
    offline,
    holdersOffline,
    networkStarting,
    networkReadyAfterMs: networkColdStart ? NETWORK_COLD_START_MS : null,
    failures: scenario === "error" ? { ...SCOPED_READ_FAILURES } : {},
    localKey: LOCAL_KEY,
    accounts: accountsFor(scenario),
    snapshot: onboarding
      ? onboardingSnapshot()
      : readySnapshot({
          empty,
          offline,
          networkStarting,
          networkColdStart,
          contactsOverride:
            mockup?.contacts ?? (scenario === "content-people" ? FIFTY_CONTACTS.slice(0, 20) : null)
              ?? (scenario === "link-map-crowd" ? [...previewContacts(), ...FIFTY_CONTACTS] : null),
          devicesOverride: mockup !== null ? [] : null,
          displayNameOverride: onboardingReady ? "" : mockup?.localDisplayName ?? null,
          mailboxRecoveryFields: mailboxRecoveryFieldsFor(scenario),
        }),
    activity: empty ? [] : previewActivity(),
    providerActivity: empty ? [] : previewProviderActivity(),
    contentSettings: previewContentSettings(),
    // The profile photos of the default fixtures' friends (test round 1, T9); a concept mockup's
    // people have none.
    photos: mockup === null && !empty && !onboarding ? previewPhotos() : {},
    directMessages: directMessagesFor(empty, scenario),
    // The DMs their authors edited (P-MULTI-DEVICE-DM, D4), by their index in the fixture.
    dmEdited: scenario === "dm-edited" ? { [accountId("aiko")]: [10, 11] } : {},
    // The DMs a newer Yappers wrote, parked by this build (P-FORWARD-COMPAT): minutes ago and type.
    dmPlaceholders:
      scenario === "dm-update-required"
        ? {
            [accountId("aiko")]: [
              [299, "application/vnd.hub.direct-message.poll.v1"],
              [18, "application/vnd.hub.direct-message.sticker.v1"],
            ],
          }
        : {},
    spaces,
    joinableSpace: BOOK_CLUB,
    dmCall: dmCallWorldFor(scenario),
    screenShare: screenShareWorldFor(scenario),
    voice,
    syncingSpaces: scenario === "syncing-space" ? SYNCING_PLACEHOLDERS : [],
    mailbox: mailboxFor({
      offline,
      onboarding,
      server,
      signup: signupBits === null ? null : { bits: signupBits, startedAt: BASE_TIME_MS },
    }),
    relays: relaysFor({ offline, onboarding, server, serverDown }),
    // The server's relay and mailbox answer no probe (`server-down`).
    serverDown,
    salvage: options.salvage ?? null,
  };
}

/** Every owner module's package id, for `--scenario package:<id>` (capture.mjs). */
export const SCENARIO_MODULE_OWNERS = {
  gallery: "P1B",
  mockups: "P0",
  shell: "P2A",
  portals: "P2A",
  spaces: "P3",
  "spaces-admin": "P4",
  voice: "P5",
  soundboard: "P5",
  messages: "P6",
  "dm-calls": "P6",
  "screen-share": "T13",
  "people-home": "P7",
  "devices-activity": "P8",
  settings: "P9",
  "sync-status": "P2A",
  onboarding: "P10",
  recovery: "P10",
  reporting: "P4",
  accounts: "156",
  webxdc: "S4",
};

const SCENARIO_MODULES = {
  reporting: REPORTING_SCENARIOS,
  gallery: GALLERY_SCENARIOS,
  mockups: MOCKUPS_SCENARIOS,
  shell: SHELL_SCENARIOS,
  portals: PORTALS_SCENARIOS,
  spaces: SPACES_SCENARIOS,
  polls: POLLS_SCENARIOS,
  "spaces-admin": SPACES_ADMIN_SCENARIOS,
  voice: VOICE_SCENARIOS,
  soundboard: SOUNDBOARD_SCENARIOS,
  messages: MESSAGES_SCENARIOS,
  "dm-calls": DM_CALLS_SCENARIOS,
  "screen-share": SCREEN_SHARE_SCENARIOS,
  gifs: EXPRESSIONS_SCENARIOS,
  "people-home": PEOPLE_HOME_SCENARIOS,
  "devices-activity": DEVICES_ACTIVITY_SCENARIOS,
  settings: SETTINGS_SCENARIOS,
  "sync-status": SYNC_STATUS_SCENARIOS,
  onboarding: ONBOARDING_SCENARIOS,
  recovery: RECOVERY_SCENARIOS,
  accounts: ACCOUNTS_SCENARIOS,
  webxdc: WEBXDC_SCENARIOS,
};

/** Every catalogue entry across every owner module, keyed by id (`?scenario=` accepts these too, section 6.3). */
export const SCENARIO_CATALOGUE = Object.fromEntries(
  Object.entries(SCENARIO_MODULES).flatMap(([module, entries]) =>
    entries.map((entry) => [entry.id, { ...entry, module }]),
  ),
);

/** Every catalogue id owned by `packageId` (P1A's `gallery-tokens`/`gallery-picker` stay with gallery.mjs's owner, P1B, until P1A's step fills them). */
export function catalogueIdsForPackage(packageId) {
  return Object.values(SCENARIO_CATALOGUE)
    .filter((entry) => SCENARIO_MODULE_OWNERS[entry.module] === packageId)
    .map((entry) => entry.id);
}

/**
 * `name` resolved against the catalogue first (a scenario id built from a
 * world plus a route, steps and named alternate `runs`), then against the
 * nine committed worlds; an unknown name resolves to the `default` world
 * with nothing else set, exactly like `resolvePreviewScenario`.
 */
export function resolveCatalogueScenario(name) {
  if (typeof name === "string" && Object.hasOwn(SCENARIO_CATALOGUE, name)) {
    return SCENARIO_CATALOGUE[name];
  }
  return { id: resolvePreviewScenario(name), world: resolvePreviewScenario(name) };
}
