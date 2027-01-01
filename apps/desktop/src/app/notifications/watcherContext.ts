import type { InboxEvent } from "./inboxModel";
// What the notification engine and its watchers share (plan slice T5): the engine's dependencies
// (every store, bridge call and output it touches, injected so the tests run it on fakes), and the
// context each watcher gets for one account's run.

import type { ConversationPageResponse } from "../../bridge/backend";
import type { AppInvalidatedEvent, InvalidationScope } from "../../bridge/stateEvents";
import type { ScopedMessage } from "../../bridge/scopedMessageDto";
import type { ScopedThreadSummary } from "../../bridge/scopedThreadDto";
import type { ConversationStore } from "../../features/messages/conversationStore";
import type { ScopedSpaceQueryStore } from "../../features/scopedSpaces/scopedSpaceQueryStore";
import type { ScopedVoiceStore } from "../../features/scopedSpaces/scopedVoiceStore";
import type { CanonicalStore } from "../../state/canonical/canonicalStore";
import type { Attention, Delivery } from "./notificationDecision";
import type {
  NotificationPreferences,
  NotificationPreferencesStore,
} from "./notificationPreferences";
import type { NotificationSounds } from "./notificationSounds";
import type { ChatLockNoticeCopy, Notice, NotificationCopy } from "./notificationText";
import type { NoticeTarget } from "./noticeTarget";
import type { OpenConversation } from "./openConversation";
import type { OsNotifier } from "./osNotifier";
import type { TaskbarBadge } from "./taskbarBadge";

/** What the engine reads from the window, when it needs it. */
export interface NotificationEnvironment {
  now(): number;
  /** The window is focused and visible: not in the background, not hidden to the tray. */
  windowFocused(): boolean;
  /** The conversation the window shows, if it shows one. */
  openConversation(): OpenConversation | null;
  pathname?(): string;
  /** The app is locked behind its password (test round 1, T30). */
  appLocked(): boolean;
  /** Calls `handler` each time the window is shown again (from the tray); returns the removal. */
  onWindowShown(handler: () => void): () => void;
  /** The wording of the current language. */
  copy(): NotificationCopy;
  /** #173: the locked-chat notice words, when the UI has them. */
  chatLockCopy?(): ChatLockNoticeCopy;
}

export interface NotificationEngineDeps {
  environment: NotificationEnvironment;
  preferences: NotificationPreferencesStore;
  queryStore: ScopedSpaceQueryStore;
  voiceStore: ScopedVoiceStore;
  canonical: CanonicalStore;
  conversations: ConversationStore;
  /** Subscribes to the backend's `app-state-changed` events; resolves with the unsubscription. */
  listen(onInvalidated: (event: AppInvalidatedEvent) => void): Promise<() => void>;
  /** A channel's newest messages, newest first. */
  fetchChannelMessages(spaceId: string, channelId: string): Promise<ScopedMessage[]>;
  /** One thread's summary (its last message, author and read position), or null when it is gone. */
  fetchThreadSummary(spaceId: string, channelId: string, anchor: string): Promise<ScopedThreadSummary | null>;
  /** Refetches a Space's channel list into the query store. */
  refreshChannels(spaceId: string): Promise<void>;
  /** Refetches a direct conversation's newest page into the conversation store. */
  refreshConversation(accountId: string, peerAccountId: string): Promise<boolean>;
  /** A direct conversation's newest page, read beside the store: no window of it moves. */
  fetchDirectMessages(peerAccountId: string): Promise<ConversationPageResponse>;
  /** Fetches a voice channel's participants into the query store. */
  fetchVoiceParticipants(spaceId: string, channelId: string): Promise<void>;
  /** Optional decorative motion; no notice payload or authority crosses this output. */
  visualNotice?(accountId: string): void;
  /** The open account's unread count, for the startup picker's badge. */
  unread?(count: number): void;
  enrichInvite?(id: string, patch: { linkHash?: string; space?: string }): void;
  emit?(event: InboxEvent, delivery: Delivery | null, notice: Notice | null): void;
  /**
   * Mobile only: whether message news written at `createdAtMs` and received here at
   * `arrivedAtMs` came while the app was away or through a catch-up, so the native side already
   * announced it or it is old news (`awayNews.ts`). Such news is kept silent.
   */
  awayNews?(createdAtMs: number, arrivedAtMs: number | null, runStartedAtMs: number): boolean;
  /** Mobile only: away news that would have notified, for a tap on the push hint (m12). */
  awayArrival?(target: NoticeTarget, createdAtMs: number): void;
  notifier: OsNotifier;
  sounds: NotificationSounds;
  badge: TaskbarBadge;
}

/** One kind of news, watched for one account's run. */
export interface Watcher {
  /** Looks at the scopes of an invalidation of the account. */
  scopes?(scopes: readonly InvalidationScope[]): void;
  /**
   * Looks again at what it watches after a full invalidation that names no scope and may hide news
   * (an overflow or a lag; the engine does not call it for a local command's).
   */
  full?(): void;
  /** Starts watching; returns the stop. */
  start(): () => void;
}

export interface WatcherContext {
  accountId: string;
  /** When the run started, in this device's Unix milliseconds. */
  startedAtMs: number;
  deps: NotificationEngineDeps;
  /** False once the run was stopped: work that was in flight must not deliver anything. */
  active(): boolean;
  preferences(): NotificationPreferences;
  attention(): Attention;
  /** Plays and shows what a decision calls for. */
  deliver(delivery: Delivery | null, notice: Notice | null, event?: InboxEvent): void;
  /** Runs `load` unless one for `key` is running: then it asks for one more run after it. */
  coalesce(key: string, load: () => Promise<void>): Promise<void>;
  /** A message's delivery, made silent when it is away or catch-up news (m2, m12). */
  messageDelivery(
    delivery: Delivery | null,
    createdAtMs: number,
    arrivedAtMs: number | null,
    target: NoticeTarget,
  ): Delivery | null;
}
