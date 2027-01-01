// A test harness for the notification engine: every dependency a fake, the stores real. Seeds a
// signed-in account with one Space (a text channel, a second text channel and a voice channel) and
// one friend, and drives the engine with the events the backend would send. Not imported by the
// app.

import { vi } from "vitest";

import type { AppSnapshot, ContactSnapshot, ConversationMessageSnapshot } from "../../bridge/backend";
import type { ScopedMessage } from "../../bridge/scopedMessageDto";
import type { ScopedThreadSummary } from "../../bridge/scopedThreadDto";
import type { ScopedChannelSummary, ScopedSpaceSummary } from "../../bridge/scopedSpacesBridge";
import type { ScopedVoiceParticipant, ScopedVoiceState } from "../../bridge/scopedVoiceBridge";
import type { AppInvalidatedEvent, InvalidationScope } from "../../bridge/stateEvents";
import { enCatalog } from "../../i18n/catalogs/en";
import { ConversationQueryAdapter } from "../../features/messages/ConversationQueryAdapter";
import { createConversationStore } from "../../features/messages/conversationStore";
import {
  SCOPED_SPACE_LIST_KEY,
  scopedChannelsKey,
  scopedVoiceParticipantsKey,
} from "../../features/scopedSpaces/scopedSpaceQueryRuntime";
import { createScopedSpaceQueryStore } from "../../features/scopedSpaces/scopedSpaceQueryStore";
import { DEFAULT_SCOPED_VOICE_SHORTCUT_PREFERENCE } from "../../features/scopedSpaces/scopedVoiceKeyBinding";
import { createScopedVoiceStore } from "../../features/scopedSpaces/scopedVoiceStore";
import { createCanonicalStore } from "../../state/canonical/canonicalStore";
import { createNotificationEngine } from "./notificationEngine";
import {
  ALICE,
  GENERAL,
  ME,
  RANDOM,
  SPACE,
  VOICE,
  channelSummary,
  contact,
  memoryStorage,
  spaceSummary,
} from "./notificationFixtures";
import type { NoticeTarget } from "./noticeTarget";
import { createNotificationPreferencesStore } from "./notificationPreferences";
import type { OpenConversation } from "./openConversation";
import type { NotificationEngineDeps } from "./watcherContext";

export const NOW = 1_000_000;

export const LOCAL_NAME = "Caner";

function snapshot(revision: number, contacts: ContactSnapshot[]): AppSnapshot {
  return {
    revision,
    backend: {
      storeOpen: true,
      schemaVersion: 1,
      supportedSchemaVersion: 1,
      contentStorageDegraded: false,
      network: { state: "ready" },
      },
    account: {
      state: "ready",
      accountId: ME,
      deviceId: "device-me",
      deviceGeneration: 1,
      profile: { displayName: LOCAL_NAME, about: null, status: null, hasAvatar: false, photoHash: null, banner: null, automated: false, revision: 1 },
      friendInvite: null,
      contacts,
      devices: { manifestId: "manifest", items: [] },
      isAdmin: false,
      backupPending: false,
    },
  };
}

export interface HarnessOptions {
  contacts?: ContactSnapshot[];
  spaces?: ScopedSpaceSummary[];
  channels?: ScopedChannelSummary[];
  awayNews?: NotificationEngineDeps["awayNews"];
  awayArrival?: NotificationEngineDeps["awayArrival"];
}

export function createHarness(options: HarnessOptions = {}) {
  const queryStore = createScopedSpaceQueryStore();
  queryStore.getState().activateAccount(ME);
  const voiceStore = createScopedVoiceStore();
  voiceStore.getState().activateAccount(ME, DEFAULT_SCOPED_VOICE_SHORTCUT_PREFERENCE);
  const canonical = createCanonicalStore();
  const conversations = createConversationStore();
  conversations.getState().activateAccount(ME);
  const memory = memoryStorage();
  const preferences = createNotificationPreferencesStore(() => memory.storage);

  const world = {
    now: NOW,
    focused: true,
    open: null as OpenConversation | null,
    /** The app is locked behind its password. */
    locked: false,
    listener: null as ((event: AppInvalidatedEvent) => void) | null,
    revision: 1,
    /** The newest page of each channel, newest first, by `space/channel`. */
    pages: new Map<string, ScopedMessage[]>(),
    /** The newest page of each direct conversation, newest first. */
    directPages: new Map<string, ConversationMessageSnapshot[]>(),
    directRead: new Map<string, string | null>(),
    participants: [] as ScopedVoiceParticipant[],
    /** The engine's window-shown handlers. */
    shown: new Set<() => void>(),
  };

  const unlisten = vi.fn();
  // `notifier.show` sees the words of each notice; the conversation a click on it opens is kept
  // apart, in `targets` (one per notice, `undefined` for a notice that names none).
  const notifier = { show: vi.fn() };
  const targets: (NoticeTarget | undefined)[] = [];
  const sounds = { play: vi.fn() };
  const badge = { update: vi.fn(), refresh: vi.fn(), clear: vi.fn() };
  const fetchChannelMessages = vi.fn(async (spaceId: string, channelId: string) => [
    ...(world.pages.get(`${spaceId}/${channelId}`) ?? []),
  ]);
  const fetchThreadSummary = vi.fn(
    async (_spaceId: string, _channelId: string, _anchor: string) => null as ScopedThreadSummary | null,
  );
  const refreshChannels = vi.fn(async (_spaceId: string) => undefined);
  const fetchVoiceParticipants = vi.fn(async (spaceId: string, channelId: string) => {
    seedParticipants(world.participants, spaceId, channelId);
  });
  const fetchDirectMessages = vi.fn(async (peerAccountId: string) => ({
    revision: world.revision,
    messages: [...(world.directPages.get(peerAccountId) ?? [])],
    nextBeforeSeq: null,
    readThroughSeq: world.directRead.get(peerAccountId) ?? null, readThroughCreatedAtMs: null,
  }));
  const adapter = new ConversationQueryAdapter(conversations, {
    getPage: (peerAccountId) => fetchDirectMessages(peerAccountId),
    markRead: async () => {
      throw new Error("the notification engine never marks a conversation read");
    },
  });
  const refreshConversation = vi.fn((accountId: string, peerAccountId: string) =>
    adapter.refreshForNotice(accountId, peerAccountId),
  );

  function seedParticipants(list: ScopedVoiceParticipant[], spaceId: string, channelId: string) {
    queryStore.getState().replace(scopedVoiceParticipantsKey(spaceId, channelId), {
      kind: "voiceParticipants",
      spaceId,
      channelId,
      status: "ready",
      participants: list,
      requestGeneration: ++world.revision,
      errorCode: null,
    });
  }

  const deps: NotificationEngineDeps = {
    environment: {
      now: () => world.now,
      windowFocused: () => world.focused,
      openConversation: () => world.open,
      appLocked: () => world.locked,
      onWindowShown: (handler) => {
        world.shown.add(handler);
        return () => void world.shown.delete(handler);
      },
      copy: () => enCatalog.notifications.toast,
    },
    preferences,
    queryStore,
    voiceStore,
    canonical,
    conversations,
    listen: (handler) => {
      world.listener = handler;
      return Promise.resolve(unlisten);
    },
    fetchChannelMessages,
    fetchThreadSummary,
    refreshChannels,
    refreshConversation,
    fetchDirectMessages,
    fetchVoiceParticipants,
    notifier: {
      show(notice) {
        const { target, ...words } = notice;
        targets.push(target);
        notifier.show(words);
      },
    },
    sounds,
    badge,
    awayNews: options.awayNews,
    awayArrival: options.awayArrival,
  };

  const engine = createNotificationEngine(deps);

  function setSpaces(spaces: ScopedSpaceSummary[]) {
    queryStore.getState().replace(SCOPED_SPACE_LIST_KEY, {
      kind: "spaceList",
      status: "ready",
      spaces,
      syncing: [],
      requestGeneration: ++world.revision,
      errorCode: null,
    });
  }

  function setChannels(spaceId: string, channels: ScopedChannelSummary[]) {
    queryStore.getState().replace(scopedChannelsKey(spaceId), {
      kind: "channels",
      spaceId,
      status: "ready",
      channels,
      categories: [],
      requestGeneration: ++world.revision,
      errorCode: null,
    });
  }

  setSpaces(options.spaces ?? [spaceSummary()]);
  setChannels(
    SPACE,
    options.channels ?? [
      channelSummary({ channelId: GENERAL, name: "general" }),
      channelSummary({ channelId: RANDOM, name: "random" }),
      channelSummary({ channelId: VOICE, name: "lounge", channelType: "voice" }),
    ],
  );
  canonical.getState().acceptSnapshot(snapshot(1, options.contacts ?? [contact({ accountId: ALICE })]));

  /** Lets the promises the engine chains on settle. */
  async function settle() {
    for (let index = 0; index < 30; index += 1) await Promise.resolve();
  }

  return {
    deps,
    engine,
    queryStore,
    voiceStore,
    canonical,
    conversations,
    preferences,
    world,
    unlisten,
    notifier,
    targets,
    sounds,
    badge,
    fetchChannelMessages,
    fetchThreadSummary,
    refreshChannels,
    refreshConversation,
    adapter,
    fetchVoiceParticipants,
    setSpaces,
    setChannels,
    settle,
    /** Starts the engine for the signed-in account and waits until it listens. */
    async start(accountId = ME) {
      engine.start(accountId);
      await settle();
    },
    /** Sends the backend's event with these scopes and waits for the engine to act on it. */
    async emit(
      scopes: InvalidationScope[],
      overrides: Partial<Pick<AppInvalidatedEvent, "accountId" | "full" | "fullCause">> = {},
    ) {
      // A full event without a stated cause is a lag: anything may have arrived.
      const { full = false, fullCause = full ? "lag" : null, ...rest } = overrides;
      world.listener?.({
        revision: ++world.revision,
        accountId: ME,
        sessionId: 1,
        full,
        fullCause,
        scopes,
        ...rest,
      });
      await settle();
    },
    /** The window is shown again from the tray. */
    showWindow() {
      for (const handler of [...world.shown]) handler();
    },
    /** Signs in a new snapshot of the account with these contacts. */
    acceptContacts(contacts: ContactSnapshot[]) {
      canonical.getState().acceptSnapshot(snapshot(++world.revision, contacts));
    },
    /** Reads this device's voice state, in `channel` or none. */
    setVoice(channel: { spaceId: string; channelId: string } | null) {
      const voice: ScopedVoiceState = {
        channel: channel === null ? null : { joinId: "1".repeat(32), video: false,
          canShare: true, ...channel, muted: false, deafened: false },
        mediaActive: false,
        mediaError: null,
        deviceState: null,
        pushToTalk: false,
        transmitHeld: false,
        inputDeviceId: null,
        outputDeviceId: null,
        aiNoiseSuppression: false,
        inputSensitivity: 0,
        systemEcho: null,
        call: { forwarded: false, relayingFor: 0, notice: null },
      };
      voiceStore.getState().applyVoice(++world.revision, voice);
    },
    /** Lands a fresh read of the voice channel's participants. */
    setParticipants(participants: ScopedVoiceParticipant[]) {
      world.participants = participants;
      seedParticipants(participants, SPACE, VOICE);
    },
  };
}

export type Harness = ReturnType<typeof createHarness>;

export function channelScope(
  channelId = GENERAL,
  spaceId = SPACE,
  mentionsReader = false,
): Extract<InvalidationScope, { kind: "spaceChannel" }> {
  return mentionsReader
    ? { kind: "spaceChannel", spaceId, channelId, mentionsReader: true }
    : { kind: "spaceChannel", spaceId, channelId };
}

export function conversationScope(peerAccountId = ALICE): InvalidationScope {
  return { kind: "conversation", peerAccountId };
}
