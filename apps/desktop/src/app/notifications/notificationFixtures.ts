// Test builders for the notification tests: a memory `Storage`, ids, and the snapshot shapes the
// watchers read. Not imported by the app.

import type { ContactSnapshot, ConversationMessageSnapshot } from "../../bridge/backend";
import type { ScopedMessage } from "../../bridge/scopedMessageDto";
import type { ScopedChannelSummary, ScopedSpaceSummary } from "../../bridge/scopedSpacesBridge";
import type { ScopedVoiceParticipant } from "../../bridge/scopedVoiceBridge";

export const ME = "a".repeat(64);
export const ALICE = "b".repeat(64);
export const BOB = "c".repeat(64);
export const SPACE = "1".repeat(64);
export const OTHER_SPACE = "3".repeat(64);
export const GENERAL = "2".repeat(64);
export const RANDOM = "4".repeat(64);
export const VOICE = "5".repeat(64);

export function memoryStorage(initial: Record<string, string> = {}) {
  const items = new Map(Object.entries(initial));
  let failWrites = false;
  const storage: Storage = {
    get length() {
      return items.size;
    },
    key: (index) => [...items.keys()][index] ?? null,
    getItem: (key) => items.get(key) ?? null,
    setItem: (key, value) => {
      if (failWrites) throw new Error("QuotaExceededError");
      items.set(key, value);
    },
    removeItem: (key) => void items.delete(key),
    clear: () => items.clear(),
  };
  return {
    storage,
    items,
    failWrites(value: boolean) {
      failWrites = value;
    },
  };
}

let counter = 0;

function nextId(): string {
  counter += 1;
  return counter.toString(16).padStart(64, "0");
}

export function scopedMessage(
  overrides: Partial<ScopedMessage> & { text?: string | null } = {},
): ScopedMessage {
  const { text, ...rest } = overrides;
  const id = nextId();
  return {
    messageId: id,
    createOperationId: id,
    authorAccountId: ALICE,
    authorDeviceId: ALICE,
    createdAtMs: 1_000_000,
    edited: false,
    content: { kind: "available", text: text === undefined ? "hello" : text, attachments: [] },
    delivery: null,
    reactions: [],
    pinned: false,
    blockedAuthor: false,
    replyTo: null,
    mentionsMe: false,
    ...rest,
  };
}

export function directMessage(
  overrides: Partial<ConversationMessageSnapshot> = {},
): ConversationMessageSnapshot {
  counter += 1;
  return {
    direction: "incoming",
    peerAccountId: ALICE,
    deliveryId: `delivery-${counter}`,
    packetId: `packet-${counter}`,
    createdAtMs: 1_000_000,
    admittedAtMs: 1_000_000,
    archiveSeq: String(counter),
    text: "hello",
    mentionsMe: false,
    replyTo: null,
    attachments: [],
    ...overrides,
  };
}

export function contact(overrides: Partial<ContactSnapshot> = {}): ContactSnapshot {
  return {
    accountId: ALICE,
    state: "accepted",
    requestId: null,
    profile: { displayName: "Alice", about: null, status: null, hasAvatar: false, photoHash: null, banner: null, revision: 1, automated: false },
    canAccept: false,
    canIgnore: false,
    canBlock: true,
    ...overrides,
  };
}

export function channelSummary(overrides: Partial<ScopedChannelSummary> = {}): ScopedChannelSummary {
  return {
    channelId: GENERAL,
    name: "general",
    mode: "read_write",
    channelType: "text",
    isPrivate: false,
    unreadCount: 0,
    categoryId: null,
    topic: null,
    icon: null,
    pinnedCount: 0,
    removedMemberMayRead: false,
    ...overrides,
  };
}

export function spaceSummary(overrides: Partial<ScopedSpaceSummary> = {}): ScopedSpaceSummary {
  return {
    spaceId: SPACE,
    name: "Atlas",
    ownerAccountId: ME,
    isOwner: false,
    isMember: true,
    permissions: [],
    isAdmin: false,
    channelCount: 1,
    avatar: null,
    archived: false,
    keysNeedUpdate: false,
    ...overrides,
  };
}

export function voiceParticipant(overrides: Partial<ScopedVoiceParticipant> = {}): ScopedVoiceParticipant {
  return { video: false,
    accountId: ALICE,
    displayName: "Alice",
    deviceId: "device-alice",
    muted: false,
    deafened: false,
    sinceMs: 1_000_000,
    isLocal: false,
    link: null,
    blocked: false,
    ...overrides,
  };
}
