// Mini apps as the UI holds them (note 33, S4): the platform's answer, each open conversation's
// instances (read from the host, never from a message body), the foreground runner and minimized phone sessions,
// and which App info or Add app dialog is open. The host owns the instance rows, the bundle and
// the native view; this store only says what the chrome shows.

import { useEffect } from "react";
import { useStore } from "zustand";
import { createStore } from "zustand/vanilla";

import type { DmAttachmentSnapshot } from "../../bridge/backend";
import { commandErrorCode } from "../../bridge/commandErrors";
import { listenMyYappsChanged } from "../../bridge/myYappSessionsBridge";
import { listenForInvalidations, type AppInvalidatedEvent } from "../../bridge/stateEvents";
import type { ScopedMessageAttachment } from "../../bridge/scopedMessageDto";
import { isMobileRuntime } from "../../shared/platform/mobileRuntime";
import { chatLockHiddenFor, chatLockStore } from "../chatLock/chatLockStore";
import type { ChatKey } from "../groups/chatModel";
import {
  answerWebxdcPermission,
  answerYappStorageQuota,
  webxdcAppRoom,
  webxdcChannelInstance,
  webxdcInstances,
  webxdcManifest,
  webxdcPermissions,
  webxdcPlatformStatus,
  type YappPermission,
  type WebxdcAnyInstance,
  type WebxdcAppRoom,
  type WebxdcChannelInstance,
  type WebxdcInstance,
} from "../../bridge/webxdcBridge";
import { catalogSourceOf } from "./catalogSources";
import type { YappPickerSource } from "./useYappPicker";
import {
  decideWebxdcGate,
  decideWebxdcQuota,
  permissionsToAsk,
  WEBXDC_STORAGE_HOST_MAX_BYTES,
} from "./webxdcGate";
import { webxdcTrust } from "./webxdcTrust";

/**
 * The conversation an instance lives in, as the chrome names it: a DM, a group or Space text channel
 * (S5), or a Space app room (S6).
 */
export type WebxdcChat =
  | { kind: "dm"; peerAccountId: string; name: string }
  | { kind: "channel"; roomId: string; channelId: string; name: string }
  | { kind: "room"; roomId: string; channelId: string; name: string };

/** S6: how "Set app / Change app" pins into an app room: keep its data or start fresh. */
export interface WebxdcPinOptions {
  resetState: boolean;
}

/** The chat-lock key of `chat` (`chatLockStore`): the DM, or the channel's Space or group. */
export function webxdcChatLockKey(chat: WebxdcChat): ChatKey {
  return chat.kind === "dm" ? `dm:${chat.peerAccountId}` : `group:${chat.roomId}`;
}

/** Whether the chat is behind its lock now: an answer read before the lock is not kept. */
function chatHidden(key: ChatKey): boolean {
  return chatLockHiddenFor(chatLockStore.getState(), key);
}

/** `stopped`: the host closed a Yapp that stopped responding (a loop, a crash); Reload opens it again. */
export type WebxdcRunnerPhase = "opening" | "open" | "failed" | "stopped";

export interface WebxdcRunner {
  instance: WebxdcAnyInstance;
  chat: WebxdcChat;
  selfName: string;
  /** Who sent the app, as its card names them: the pane's "sent by" and App info's "added by". */
  senderName: string;
  /** The bundle's file in its DM or channel message: fetched first when it is not on this device. */
  bundle: DmAttachmentSnapshot | ScopedMessageAttachment;
  phase: WebxdcRunnerPhase;
  errorCode: string | null;
  /** Bumped by Try again so the pane starts the open once more. */
  attempt: number;
}

/** The host's code for an Android System WebView without the features a mini app view needs. */
export const WEBVIEW_OUTDATED = "webview_outdated";
/** Android older than 11: a Yapp's own process is not possible there. */
export const ANDROID_OUTDATED = "android_outdated";
/** The engine self-test found WebRTC, capture or network hints reachable: Yapps are off until a restart. */
export const ENGINE_CHECK_FAILED = "engine_check_failed";

/** Android System WebView on Google Play, where the user updates it. */
export const WEBVIEW_PLAY_URL = "https://play.google.com/store/apps/details?id=com.google.android.webview";

/** The request that opens one app, before the pane exists. */
export type WebxdcOpenRequest = Omit<WebxdcRunner, "phase" | "errorCode" | "attempt">;

/**
 * An open the safety gate stopped: the introduction, then the trust card for one bundle, then a raise
 * of the storage quota the Yapp declares, then the permissions it declares and was never asked about
 * on this device.
 */
export interface WebxdcGate {
  request: WebxdcOpenRequest;
  step: "intro" | "trust" | "storage" | "permission";
  /** The permissions the permission step asks about. */
  permissions?: readonly YappPermission[];
  /** The bundle's hash differs from the one trusted under the same app name. */
  changed: boolean;
  /** The app's instance is one this device added from the signed catalog. */
  official: boolean;
  /** The storage raise the storage step asks about. */
  quota?: { previousBytes: number; nowBytes: number };
}

/** The name the gate shows for an app: the manifest's, else the file's. */
function gateAppName(request: WebxdcOpenRequest): string {
  return request.instance.manifestName.trim() || request.instance.bundleFileName;
}

export interface WebxdcState {
  accountId: string | null;
  /** Whether this platform runs mini apps; null until the host answered. */
  available: boolean | null;
  /** Why not, when the user can fix it: `webview_outdated`. */
  unavailableCode: string | null;
  /** Instances by peer account, oldest first. */
  instances: ReadonlyMap<string, readonly WebxdcInstance[]>;
  /** Channel apps by their message's create operation; `null`: the `.xdc` is a plain file. */
  channelApps: ReadonlyMap<string, WebxdcChannelInstance | null>;
  /** S6: app rooms by `appRoomKey`, as the host last answered. */
  appRooms: ReadonlyMap<string, WebxdcAppRoom>;
  /** Why an app room that was never read could not be, by `appRoomKey`. */
  appRoomErrors: ReadonlyMap<string, string>;
  runner: WebxdcRunner | null;
  minimized: readonly WebxdcRunner[];
  /** The safety question an open is waiting on, if any (nothing loads meanwhile). */
  gate: WebxdcGate | null;
  info: { instance: string; chat: WebxdcChat; addedBy: string } | null;
  addTo: WebxdcChat | null;
  /** Counts the openings of Add app: what one opening prepares never reaches another. */
  addOpening: number;
  addSource: YappPickerSource;
  /** S6: how Add app pins when `addTo` is an app room. */
  addPin: WebxdcPinOptions;
  /** An add link (`yappers://yapps/add?src=`) waiting for the person's confirmation. */
  linkAdd: string | null;
  /**
   * A Yapp a tapped reminder asked to open (`yappReminders.ts`): the card, the pinned strip or the
   * app room showing this instance opens it once, while it is fresh.
   */
  pendingOpen: { instance: string; atMs: number } | null;
}

const EMPTY: Omit<WebxdcState, "accountId"> = {
  available: null,
  unavailableCode: null,
  instances: new Map(),
  channelApps: new Map(),
  appRooms: new Map(),
  appRoomErrors: new Map(),
  runner: null,
  minimized: [],
  gate: null,
  info: null,
  addTo: null,
  addOpening: 0,
  addSource: "official",
  addPin: { resetState: false },
  linkAdd: null,
  pendingOpen: null,
};

/** S6: the key of one app room in `appRooms`. */
export function appRoomKey(roomId: string, channelId: string): string {
  return `${roomId}:${channelId}`;
}

export const webxdcStore = createStore<WebxdcState>()(() => ({ accountId: null, ...EMPTY }));

export function useWebxdcStore<Selected>(selector: (state: WebxdcState) => Selected): Selected {
  return useStore(webxdcStore, selector);
}

/** A new account starts with nothing of the last one's (the host closed its view already). */
export function activateWebxdcAccount(accountId: string | null): void {
  const { accountId: before, addOpening } = webxdcStore.getState();
  if (before === accountId) return;
  asked = null;
  webxdcStore.setState({ accountId, ...EMPTY, addOpening, instances: new Map(), channelApps: new Map(), appRooms: new Map() });
  if (accountId === null) return;
  void webxdcPlatformStatus().then(
    (status) => {
      if (webxdcStore.getState().accountId === accountId) {
        webxdcStore.setState({ available: status.available, unavailableCode: status.reasonCode });
      }
    },
    () => {
      if (webxdcStore.getState().accountId === accountId) webxdcStore.setState({ available: false });
    },
  );
}

/** Cards or visible pinned chips on screen, so an update reads only what they show. */
const mountedDmCards = new Map<string, number>();
const mountedChannelCards = new Map<string, { roomId: string; channelId: string; operationId: string; count: number }>();
const pinnedDmCards = new Map<string, number>();
const pinnedChannelCards = new Map<string, { roomId: string; channelId: string; operationId: string; count: number }>();
/** Conversations an update skipped because no card or pinned chip showed them yet. */
const staleDmConversations = new Set<string>();
const staleChannelApps = new Set<string>();
/** Per-conversation notification counters, read start revisions, and latest applied read. */
const dmUpdateRevision = new Map<string, number>();
const dmAppliedRead = new Map<string, number>();
let dmReadCounter = 0;
const channelUpdateRevision = new Map<string, number>();
const channelAppliedRead = new Map<string, number>();
let channelReadCounter = 0;

const channelCardKey = (roomId: string, channelId: string, operationId: string) =>
  `${roomId}:${channelId}:${operationId}`;

function markDmStale(peerAccountId: string): void {
  staleDmConversations.add(peerAccountId);
  dmUpdateRevision.set(peerAccountId, (dmUpdateRevision.get(peerAccountId) ?? 0) + 1);
}

function markChannelStale(roomId: string, channelId: string, operationId: string): void {
  const key = channelCardKey(roomId, channelId, operationId);
  staleChannelApps.add(key);
  channelUpdateRevision.set(key, (channelUpdateRevision.get(key) ?? 0) + 1);
}

function dmWatched(peerAccountId: string): boolean {
  return (mountedDmCards.get(peerAccountId) ?? 0) > 0 || (pinnedDmCards.get(peerAccountId) ?? 0) > 0;
}

function channelWatched(roomId: string, channelId: string, operationId: string): boolean {
  const key = channelCardKey(roomId, channelId, operationId);
  return mountedChannelCards.has(key) || pinnedChannelCards.has(key);
}

/** Read one conversation's instances again; a failed read keeps what was shown. */
export async function refreshWebxdcInstances(peerAccountId: string): Promise<void> {
  const accountId = webxdcStore.getState().accountId;
  if (accountId === null) return;
  const read = ++dmReadCounter;
  const startedAt = dmUpdateRevision.get(peerAccountId) ?? 0;
  try {
    const list = await webxdcInstances(peerAccountId);
    if (webxdcStore.getState().accountId !== accountId) return;
    if (read < (dmAppliedRead.get(peerAccountId) ?? 0) || chatHidden(`dm:${peerAccountId}`)) return;
    dmAppliedRead.set(peerAccountId, read);
    const instances = new Map(webxdcStore.getState().instances);
    instances.set(peerAccountId, list);
    webxdcStore.setState({ instances });
    if (startedAt === (dmUpdateRevision.get(peerAccountId) ?? 0)) {
      staleDmConversations.delete(peerAccountId);
    }
    const { runner, minimized } = webxdcStore.getState();
    for (const app of runner ? [...minimized, runner] : minimized) {
      const fresh = list.find((item) => item.instance === app.instance.instance);
      if (fresh) replaceRunnerInstance(fresh);
    }
  } catch {
    // A locked chat or a busy store answers later; the cards keep their last state.
  }
}

function trackWebxdcSummary(chat: WebxdcChat, operationId: string | null, pinned: boolean): () => void {
  if (chat.kind === "dm") {
    const peer = chat.peerAccountId;
    const watched = pinned ? pinnedDmCards : mountedDmCards;
    const wasWatched = dmWatched(peer);
    watched.set(peer, (watched.get(peer) ?? 0) + 1);
    if (!wasWatched && staleDmConversations.has(peer)) void refreshWebxdcInstances(peer);
    return () => {
      const count = (watched.get(peer) ?? 1) - 1;
      if (count > 0) watched.set(peer, count);
      else watched.delete(peer);
    };
  }
  if (operationId === null) return () => undefined;
  const key = channelCardKey(chat.roomId, chat.channelId, operationId);
  const watched = pinned ? pinnedChannelCards : mountedChannelCards;
  const wasWatched = channelWatched(chat.roomId, chat.channelId, operationId);
  const current = watched.get(key);
  watched.set(key, {
    roomId: chat.roomId,
    channelId: chat.channelId,
    operationId,
    count: (current?.count ?? 0) + 1,
  });
  if (!wasWatched && staleChannelApps.has(key)) {
    void refreshChannelApp(chat.roomId, chat.channelId, operationId);
  }
  return () => {
    const entry = watched.get(key);
    if (entry === undefined) return;
    if (entry.count > 1) watched.set(key, { ...entry, count: entry.count - 1 });
    else watched.delete(key);
  };
}

/** Registers one mounted Yapp card; returns the cleanup that removes it. */
export function trackWebxdcCard(chat: WebxdcChat, operationId: string | null): () => void {
  return trackWebxdcSummary(chat, operationId, false);
}

/** Registers one visible pinned Yapp chip so its summary refreshes even without a card. */
export function trackWebxdcPinned(chat: WebxdcChat, operationId: string | null): () => void {
  return trackWebxdcSummary(chat, operationId, true);
}

function channelCardsIn(
  cards: Iterable<{ roomId: string; channelId: string; operationId: string }>,
  roomId: string,
  channelId: string,
) {
  return [...cards].filter((card) => card.roomId === roomId && card.channelId === channelId);
}

function mountedChannelCardsIn(roomId: string, channelId: string) {
  return channelCardsIn(mountedChannelCards.values(), roomId, channelId);
}

function pinnedChannelCardsIn(roomId: string, channelId: string) {
  return channelCardsIn(pinnedChannelCards.values(), roomId, channelId);
}

function markCachedSummariesStale(): void {
  const state = webxdcStore.getState();
  const dmPeers = new Set([
    ...state.instances.keys(),
    ...mountedDmCards.keys(),
    ...pinnedDmCards.keys(),
  ]);
  for (const peer of dmPeers) markDmStale(peer);
  const channels = new Map<string, { roomId: string; channelId: string; operationId: string }>();
  for (const [operationId, app] of state.channelApps) {
    if (app === null || app === undefined) continue;
    channels.set(channelCardKey(app.roomId, app.channelId, operationId), {
      roomId: app.roomId,
      channelId: app.channelId,
      operationId,
    });
  }
  for (const card of [...mountedChannelCards.values(), ...pinnedChannelCards.values()]) {
    channels.set(channelCardKey(card.roomId, card.channelId, card.operationId), card);
  }
  for (const card of channels.values()) {
    markChannelStale(card.roomId, card.channelId, card.operationId);
  }
}

/**
 * Read the mounted cards' and visible pinned chips' conversations and channel apps again after
 * the host says a Yapp update moved its store (`my-yapps-changed`). A failed read keeps what was
 * shown and leaves its summary marked stale for the next card mount.
 */
export async function refreshWebxdcUpdates(): Promise<void> {
  if (webxdcStore.getState().accountId === null) return;
  const dmPeers = new Set([...mountedDmCards.keys(), ...pinnedDmCards.keys()]);
  const channelCards = new Map<string, { roomId: string; channelId: string; operationId: string }>();
  for (const card of [...mountedChannelCards.values(), ...pinnedChannelCards.values()]) {
    channelCards.set(channelCardKey(card.roomId, card.channelId, card.operationId), card);
  }
  await Promise.all([
    ...[...dmPeers].map((peer) => refreshWebxdcInstances(peer)),
    ...[...channelCards.values()].map((card) =>
      refreshChannelApp(card.roomId, card.channelId, card.operationId)),
  ]);
}

/** How long `my-yapps-changed` events settle before one refresh pass runs. */
export const WEBXDC_UPDATE_SYNC_DELAY_MS = 400;

/**
 * Keeps the mounted cards' listed rows current while the account's shell runs: every accepted
 * Yapp update, authored here or synced from another device, emits `my-yapps-changed`, and a
 * channel change reads the visible channel cards so their queued updates apply even with the pane
 * closed. A realtime Yapp emits many of these a second, so a burst is coalesced into one refresh:
 * at most one refresh runs at a time, events during it mark it dirty for one more after it
 * finishes, and a trailing delay lets a burst settle first. Returns the stop (no refresh runs
 * after it).
 */
export function startWebxdcUpdateSync(): () => void {
  let stopped = false;
  let unlisten: (() => void) | null = null;
  let unlistenInvalidations: (() => void) | null = null;
  let timer: ReturnType<typeof setTimeout> | null = null;
  let inFlight = false;
  let dirty = false;
  let pendingAll = false;
  const pendingChannels = new Map<string, { roomId: string; channelId: string; operationId: string }>();

  function run() {
    if (stopped || inFlight) return;
    if (timer !== null) {
      clearTimeout(timer);
      timer = null;
    }
    const all = pendingAll;
    const channels = [...pendingChannels.values()];
    pendingAll = false;
    pendingChannels.clear();
    if (!all && channels.length === 0) return;
    inFlight = true;
    const finish = () => {
      inFlight = false;
      if (stopped || !dirty) return;
      dirty = false;
      schedule();
    };
    const work = all
      ? refreshWebxdcUpdates()
      : Promise.all(channels.map((card) =>
        refreshChannelApp(card.roomId, card.channelId, card.operationId))).then(() => undefined);
    void work.then(finish, finish);
  }

  function schedule() {
    if (stopped || timer !== null) return;
    timer = setTimeout(() => {
      timer = null;
      run();
    }, WEBXDC_UPDATE_SYNC_DELAY_MS);
  }

  function markDirty() {
    if (stopped) return;
    if (inFlight) dirty = true;
    else schedule();
  }

  const onChange = () => {
    if (stopped) return;
    markCachedSummariesStale();
    pendingAll = true;
    markDirty();
  };

  const onInvalidated = (event: AppInvalidatedEvent) => {
    if (stopped) return;
    const accountId = webxdcStore.getState().accountId;
    if (accountId === null || (event.accountId !== null && event.accountId !== accountId)) return;
    let matched = false;
    for (const scope of event.scopes) {
      if (scope.kind !== "spaceChannel") continue;
      for (const card of [
        ...mountedChannelCardsIn(scope.spaceId, scope.channelId),
        ...pinnedChannelCardsIn(scope.spaceId, scope.channelId),
      ]) {
        markChannelStale(card.roomId, card.channelId, card.operationId);
        pendingChannels.set(card.operationId, {
          roomId: card.roomId,
          channelId: card.channelId,
          operationId: card.operationId,
        });
        matched = true;
      }
      for (const [operationId, app] of webxdcStore.getState().channelApps) {
        if (app === null || app === undefined) continue;
        if (app.roomId === scope.spaceId && app.channelId === scope.channelId) {
          markChannelStale(scope.spaceId, scope.channelId, operationId);
        }
      }
    }
    if (event.full) {
      markCachedSummariesStale();
      if (mountedDmCards.size > 0 || mountedChannelCards.size > 0
        || pinnedDmCards.size > 0 || pinnedChannelCards.size > 0) {
        pendingAll = true;
        matched = true;
      }
    }
    if (matched) markDirty();
  };

  void listenMyYappsChanged(onChange).then(
    (stop) => {
      if (stopped) stop();
      else unlisten = stop;
    },
    () => undefined,
  );
  void listenForInvalidations(onInvalidated).then(
    (stop) => {
      if (stopped) stop();
      else unlistenInvalidations = stop;
    },
    () => undefined,
  );
  return () => {
    stopped = true;
    dirty = false;
    pendingAll = false;
    pendingChannels.clear();
    staleDmConversations.clear();
    staleChannelApps.clear();
    if (timer !== null) {
      clearTimeout(timer);
      timer = null;
    }
    unlisten?.();
    unlisten = null;
    unlistenInvalidations?.();
    unlistenInvalidations = null;
  };
}

/** Read one channel message's app again (S5): the host writes the instance the first time a card
 * asks. A failed read keeps what was shown.
 */
export async function refreshChannelApp(
  roomId: string,
  channelId: string,
  operationId: string,
): Promise<WebxdcChannelInstance | null | undefined> {
  const accountId = webxdcStore.getState().accountId;
  if (accountId === null) return undefined;
  const key = channelCardKey(roomId, channelId, operationId);
  const read = ++channelReadCounter;
  const startedAt = channelUpdateRevision.get(key) ?? 0;
  try {
    const app = await webxdcChannelInstance(roomId, channelId, operationId);
    if (webxdcStore.getState().accountId !== accountId || chatHidden(`group:${roomId}`)) return undefined;
    if (read < (channelAppliedRead.get(key) ?? 0)) {
      const cached = webxdcStore.getState().channelApps.get(operationId);
      if (cached === null) return null;
      return cached !== undefined
        && cached.roomId === roomId
        && cached.channelId === channelId
        && cached.operationId === operationId
        ? cached
        : undefined;
    }
    channelAppliedRead.set(key, read);
    const channelApps = new Map(webxdcStore.getState().channelApps);
    channelApps.set(operationId, app);
    webxdcStore.setState({ channelApps });
    if (startedAt === (channelUpdateRevision.get(key) ?? 0)) {
      staleChannelApps.delete(key);
    }
    if (app !== null && app !== undefined) replaceRunnerInstance(app);
    return app;
  } catch {
    // A locked Space or a busy store answers later; the card keeps its last state.
    return undefined;
  }
}

/** Keep one channel message's app card in step: read once when the row shows. */
export function useChannelApp(roomId: string, channelId: string, operationId: string, isApp: boolean): WebxdcChannelInstance | null | undefined {
  const accountId = useWebxdcStore((state) => state.accountId);
  const app = useWebxdcStore((state) => state.channelApps.get(operationId));
  useEffect(() => {
    if (accountId !== null && isApp) void refreshChannelApp(roomId, channelId, operationId);
  }, [accountId, roomId, channelId, operationId, isApp]);
  return app;
}

/** Read the chat's instances again, whichever kind of chat it is. */
export async function refreshWebxdcChat(chat: WebxdcChat, instance: WebxdcAnyInstance): Promise<void> {
  if (chat.kind === "dm") return refreshWebxdcInstances(chat.peerAccountId);
  if (chat.kind === "room") return refreshAppRoom(chat.roomId, chat.channelId);
  if ("operationId" in instance) {
    await refreshChannelApp(chat.roomId, chat.channelId, instance.operationId);
  }
}

/** The instance App info shows: the chat's listed one, else the running one. */
export function webxdcInfoInstance(state: WebxdcState): WebxdcAnyInstance | undefined {
  const info = state.info;
  if (info === null) return undefined;
  const listed = info.chat.kind === "dm"
    ? state.instances.get(info.chat.peerAccountId)?.find((item) => item.instance === info.instance)
    : [...state.channelApps.values()].find((item) => item !== null && item.instance === info.instance) ?? undefined;
  return listed ?? (state.runner?.instance.instance === info.instance ? state.runner.instance : undefined);
}

/** The `.xdc` messages a page shows, as one key: a new one means the host may hold a new instance. */
export function webxdcMessageKey(history: ReadonlyArray<{ deliveryId: string; attachments: ReadonlyArray<{ fileName: string }> }>): string {
  return history
    .filter((message) => message.attachments.some((file) => file.fileName.toLowerCase().endsWith(".xdc")))
    .map((message) => message.deliveryId)
    .join(",");
}

/**
 * Keep one conversation's instances in step with its timeline: read once when it opens, and again
 * whenever a `.xdc` message appears in the page.
 */
export function useWebxdcConversation(
  peerAccountId: string,
  history: ReadonlyArray<{ deliveryId: string; attachments: ReadonlyArray<{ fileName: string }> }>,
): void {
  const key = webxdcMessageKey(history);
  const accountId = useWebxdcStore((state) => state.accountId);
  useEffect(() => {
    if (accountId !== null) void refreshWebxdcInstances(peerAccountId);
  }, [accountId, peerAccountId, key]);
}

/** The app room reads started so far, and by room the newest started and the newest shown. */
let roomReads = 0;
const roomStarted = new Map<string, number>();
const roomShown = new Map<string, number>();

function setAppRoomError(key: string, code: string | null): void {
  const held = webxdcStore.getState().appRoomErrors;
  if (code === null && !held.has(key)) return;
  const appRoomErrors = new Map(held);
  if (code === null) appRoomErrors.delete(key);
  else appRoomErrors.set(key, code);
  webxdcStore.setState({ appRoomErrors });
}

/**
 * S6: read one app room again: its pin, and the instance the host writes the first time it sees
 * the pin with its bundle's message. A failed read keeps what was shown, and a room that never
 * showed says why; an answer older than the one shown is dropped.
 */
export async function refreshAppRoom(roomId: string, channelId: string): Promise<void> {
  const accountId = webxdcStore.getState().accountId;
  if (accountId === null) return;
  const key = appRoomKey(roomId, channelId);
  const read = ++roomReads;
  roomStarted.set(key, read);
  try {
    const room = await webxdcAppRoom(roomId, channelId);
    if (webxdcStore.getState().accountId !== accountId || read < (roomShown.get(key) ?? 0)) return;
    roomShown.set(key, read);
    const appRooms = new Map(webxdcStore.getState().appRooms);
    appRooms.set(key, room);
    webxdcStore.setState({ appRooms });
    setAppRoomError(key, null);
    const { runner, minimized } = webxdcStore.getState();
    for (const app of minimized) {
      if (app.chat.kind !== "room" || app.chat.roomId !== roomId || app.chat.channelId !== channelId) continue;
      const fresh = appRoomInstance(roomId, channelId, room);
      if (fresh?.instance === app.instance.instance) replaceRunnerInstance(fresh);
      else dismissBubble(app.instance.instance);
    }
    if (runner !== null && runner.chat.kind === "room"
      && runner.chat.roomId === roomId && runner.chat.channelId === channelId) {
      const fresh = appRoomInstance(roomId, channelId, room);
      if (fresh === null) {
        webxdcStore.setState({ runner: null });
      } else if (fresh.instance === runner.instance.instance) {
        replaceRunnerInstance(fresh);
      } else {
        reopenFresh(runner, fresh);
      }
    }
  } catch (error) {
    // A locked Space or a busy store answers later; the room keeps its last state.
    const state = webxdcStore.getState();
    if (state.accountId === accountId && !state.appRooms.has(key) && roomStarted.get(key) === read) {
      setAppRoomError(key, commandErrorCode(error));
    }
  }
}

/** The reader's Retry on a room that could not be read: it shows as loading again. */
export function retryAppRoom(roomId: string, channelId: string): void {
  setAppRoomError(appRoomKey(roomId, channelId), null);
  void refreshAppRoom(roomId, channelId);
}

/** S6: keep one app room in step: read when it shows and whenever `version` (the channel's state) moves. */
export function useAppRoom(roomId: string, channelId: string, version: unknown): WebxdcAppRoom | undefined {
  const accountId = useWebxdcStore((state) => state.accountId);
  const room = useWebxdcStore((state) => state.appRooms.get(appRoomKey(roomId, channelId)));
  useEffect(() => {
    if (accountId !== null) void refreshAppRoom(roomId, channelId);
  }, [accountId, roomId, channelId, version]);
  return room;
}

/**
 * S6: the app room's instance in the shape the runner, pane and App info read (a channel app's,
 * context "room"), once the pinned bundle's message is on this device; `null` before.
 */
export function appRoomInstance(roomId: string, channelId: string, room: WebxdcAppRoom): WebxdcChannelInstance | null {
  const pin = room.pin;
  if (pin === null || pin.instance === null || pin.bundleOperationId === null || pin.bundleOriginId === null) return null;
  return {
    instance: pin.instance,
    roomId,
    channelId,
    operationId: pin.bundleOperationId,
    createdBy: pin.pinnedBy,
    context: "room",
    manifestName: pin.name,
    iconHash: null,
    bundleHash: pin.bundleHash,
    bundleOriginId: pin.bundleOriginId,
    bundleFileName: pin.bundleFileName ?? "",
    bundleBytes: pin.bundleBytes,
    lastSerial: 0,
    lastSeenSerial: 0,
    summary: null,
    needsNewer: pin.needsNewer,
  };
}

/** The instance a DM message carries, when the host holds one for it. */
export function instanceForMessage(
  state: Pick<WebxdcState, "instances">,
  peerAccountId: string,
  deliveryId: string,
): WebxdcInstance | undefined {
  return state.instances.get(peerAccountId)?.find((instance) => instance.deliveryId === deliveryId);
}

/** Keep the keyed pane mounted. Its native view and update subscriptions stay alive. */
export function minimizeYapp(): void {
  const { runner, minimized } = webxdcStore.getState();
  if (runner?.phase !== "open" || !isMobileRuntime()) return;
  webxdcStore.setState({ runner: null, minimized: [...minimized, runner] });
}

/** The host closes these native views before removing their storage. */
export function forgetYappSessions(instances: readonly string[]): void {
  const { minimized, runner } = webxdcStore.getState();
  const gone = new Set(instances);
  const kept = minimized.filter((item) => !gone.has(item.instance.instance));
  const current = runner && gone.has(runner.instance.instance) ? null : runner;
  if (current !== runner || kept.length !== minimized.length) {
    webxdcStore.setState({ runner: current, minimized: kept });
  }
}

export function dismissBubble(instance: string): void {
  const { minimized } = webxdcStore.getState();
  if (minimized.some((item) => item.instance.instance === instance)) {
    webxdcStore.setState({ minimized: minimized.filter((item) => item.instance.instance !== instance) });
  }
}

export function resumeYapp(instance: string): void {
  const { runner, minimized } = webxdcStore.getState();
  const target = minimized.find((item) => item.instance.instance === instance);
  if (!target) return;
  const rest = minimized.filter((item) => item !== target);
  if (runner?.phase === "open") rest.push(runner);
  asked = null;
  webxdcStore.setState({ runner: target, minimized: rest, gate: null });
}

/** Load the app's pane; only the gate's answered opens reach here. */
function startWebxdcRunner(request: WebxdcOpenRequest): void {
  const { runner, minimized } = webxdcStore.getState();
  const id = request.instance.instance;
  if (runner?.instance.instance === id && runner.phase === "open") return;
  const rest = minimized.filter((item) => item.instance.instance !== id);
  if (isMobileRuntime() && runner?.phase === "open") rest.push(runner);
  webxdcStore.setState({ runner: { ...request, phase: "opening", errorCode: null, attempt: 0 }, minimized: rest });
}

/**
 * The one open being answered: its gate shows, or its permissions or answers are on their way to or
 * from the host. A newer open, a resume, Cancel, the chat's lock and an account switch each take its
 * place, and an answer that arrives for an open that is no longer this one does nothing.
 */
let asked: { request: WebxdcOpenRequest } | null = null;

/** Makes `request` the one open being answered and takes the last question away. */
function askFor(request: WebxdcOpenRequest): { request: WebxdcOpenRequest } {
  const open = { request };
  asked = open;
  if (webxdcStore.getState().gate !== null) webxdcStore.setState({ gate: null });
  return open;
}

/**
 * The permissions `request`'s Yapp declares and was never asked about. A bundle that cannot be read
 * yet (not on this device) or a failed read asks nothing: the Yapp opens without the permission,
 * its calls are refused, and the next open asks.
 */
async function permissionsAsked(request: WebxdcOpenRequest): Promise<YappPermission[]> {
  try {
    const manifest = await webxdcManifest(request.instance.instance, request.instance.bundleHash);
    if (manifest.permissions.length === 0) return [];
    return permissionsToAsk(manifest.permissions, await webxdcPermissions(request.instance.bundleHash));
  } catch {
    return [];
  }
}

/** The last step before the pane: ask about undecided permissions, else open. */
async function openAfterPermissions(open: { request: WebxdcOpenRequest }): Promise<void> {
  const { request } = open;
  const ask = await permissionsAsked(request);
  if (asked !== open) return;
  if (ask.length === 0) {
    asked = null;
    startWebxdcRunner(request);
    return;
  }
  webxdcStore.setState({
    gate: { request, step: "permission", changed: false, official: false, permissions: ask },
  });
}

/**
 * The permission step's answer: remember it for this Yapp on this device, then open. A failed
 * write still opens; the Yapp's calls are then refused and the next open asks again.
 */
export async function answerWebxdcPermissions(allow: boolean): Promise<void> {
  const gate = webxdcStore.getState().gate;
  if (gate === null || gate.step !== "permission") return;
  const open = askFor(gate.request);
  for (const permission of gate.permissions ?? []) {
    try {
      await answerWebxdcPermission(gate.request.instance.bundleHash, permission, allow);
    } catch {
      // Asked again on the next open.
    }
  }
  if (asked !== open) return;
  asked = null;
  startWebxdcRunner(gate.request);
}

/** A tapped reminder's Yapp: whatever shows this instance opens it (see `pendingOpen`). */
export function requestWebxdcOpenFromReminder(instance: string, now = Date.now()): void {
  webxdcStore.setState({ pendingOpen: { instance, atMs: now } });
}

/** How long a tapped reminder's open waits for its card or strip to show. */
export const PENDING_OPEN_MS = 60_000;

/**
 * Whether `instance` is the one a tapped reminder asked for, still fresh; the first caller takes it,
 * so the card, the strip and the app room never open it twice.
 */
export function takePendingOpen(instance: string, now = Date.now()): boolean {
  const pending = webxdcStore.getState().pendingOpen;
  if (pending === null || pending.instance !== instance) return false;
  webxdcStore.setState({ pendingOpen: null });
  return now - pending.atMs <= PENDING_OPEN_MS;
}

/**
 * A fresh row for the running app: the same hash keeps the pane and takes the fresh names/summary;
 * a changed hash closes the old pane and runs the gate again from the new bytes.
 */
function replaceRunnerInstance(fresh: WebxdcAnyInstance): void {
  const { minimized } = webxdcStore.getState();
  const bubble = minimized.find((item) => item.instance.instance === fresh.instance);
  if (bubble) {
    if (bubble.instance.bundleHash !== fresh.bundleHash) dismissBubble(fresh.instance);
    else webxdcStore.setState({ minimized: minimized.map((item) => item === bubble ? { ...item, instance: fresh } : item) });
    return;
  }
  const runner = webxdcStore.getState().runner;
  if (runner === null || runner.instance.instance !== fresh.instance) return;
  if (runner.instance.bundleHash === fresh.bundleHash) {
    webxdcStore.setState({ runner: { ...runner, instance: fresh } });
    return;
  }
  reopenFresh(runner, fresh);
}

/** The running app's bytes changed: its pane closes and it asks again, unless another open is being answered. */
function reopenFresh(runner: WebxdcRunner, fresh: WebxdcAnyInstance): void {
  const { gate } = webxdcStore.getState();
  webxdcStore.setState({ runner: null });
  if (asked !== null || gate !== null) return;
  requestWebxdcOpen({ ...runner, instance: fresh, bundle: bundleForFreshInstance(runner, fresh) });
}

/** The bundle snapshot the runner needs, with the fresh row's file identity. */
function bundleForFreshInstance(runner: WebxdcRunner, fresh: WebxdcAnyInstance) {
  if ("deliveryId" in fresh) {
    return { ...(runner.bundle as DmAttachmentSnapshot), contentId: fresh.bundleContentId, fileName: fresh.bundleFileName, plaintextBytes: fresh.bundleBytes };
  }
  return { ...(runner.bundle as ScopedMessageAttachment), originOperationId: fresh.bundleOriginId, fileName: fresh.bundleFileName, plaintextBytes: fresh.bundleBytes };
}

/**
 * The one path every mini app open takes (a DM, group or Space card, an app room's Start): ask the
 * one-time introduction if this account has not read it, then the trust card for a new bundle hash,
 * and load the app only once both are answered. Cancel leaves the app unopened.
 */
export function requestWebxdcOpen(request: WebxdcOpenRequest): void {
  const id = request.instance.instance;
  const parked = webxdcStore.getState().minimized.find((item) => item.instance.instance === id);
  if (parked?.instance.bundleHash === request.instance.bundleHash) {
    resumeYapp(id);
    return;
  }
  if (parked) dismissBubble(id);
  const open = askFor(request);
  const name = gateAppName(request);
  const decision = decideWebxdcGate({
    introAccepted: webxdcTrust.introAccepted(),
    trusted: webxdcTrust.isTrusted(request.instance.bundleHash),
    changed: webxdcTrust.changed(request.instance.bundleHash, name),
    official: catalogSourceOf(request.instance) !== null,
  });
  if (decision.kind === "open") {
    void openAfterPermissions(open);
    return;
  }
  webxdcStore.setState({
    gate: {
      request,
      step: decision.kind,
      changed: decision.kind === "trust" ? decision.changed : false,
      official: decision.kind === "trust" ? decision.official : false,
    },
  });
}

/** The introduction's Continue, once its word matches: remember it, then ask trust or open. */
export function confirmWebxdcIntro(): void {
  const gate = webxdcStore.getState().gate;
  if (gate === null || gate.step !== "intro") return;
  webxdcTrust.acceptIntro();
  const name = gateAppName(gate.request);
  if (webxdcTrust.isTrusted(gate.request.instance.bundleHash)) {
    void openAfterPermissions(askFor(gate.request));
    return;
  }
  webxdcStore.setState({
    gate: {
      ...gate,
      step: "trust",
      changed: webxdcTrust.changed(gate.request.instance.bundleHash, name),
      official: catalogSourceOf(gate.request.instance) !== null,
    },
  });
}

/** The trust card's "I trust this app": remember this bundle's hash, then ask a
 * storage raise, the permissions or open it. */
export function trustWebxdcApp(declaredQuotaBytes: number | null = null): void {
  const gate = webxdcStore.getState().gate;
  if (gate === null || gate.step !== "trust") return;
  const hash = gate.request.instance.bundleHash;
  if (declaredQuotaBytes !== null) {
    const effective = Math.min(declaredQuotaBytes, WEBXDC_STORAGE_HOST_MAX_BYTES);
    const quota = decideWebxdcQuota(declaredQuotaBytes, webxdcTrust.quota(hash));
    if (quota !== null) {
      // Trust is recorded only with the storage answer, so Cancel asks both
      // again on the next open.
      webxdcStore.setState({ gate: { ...gate, step: "storage", quota } });
      return;
    }
    // A lower declaration applies without a question; the host keeps the
    // lower cap for the next open.
    void answerYappStorageQuota(hash, effective).catch(() => undefined);
  }
  webxdcTrust.trust(hash, gateAppName(gate.request));
  void openAfterPermissions(askFor(gate.request));
}

/** The storage card's OK: remember the quota, then ask about permissions or open the app. */
export async function acceptWebxdcQuota(): Promise<void> {
  const gate = webxdcStore.getState().gate;
  if (gate === null || gate.step !== "storage" || gate.quota === undefined) return;
  const open = askFor(gate.request);
  const hash = gate.request.instance.bundleHash;
  webxdcTrust.trust(hash, gateAppName(gate.request));
  webxdcTrust.grantQuota(hash, gate.quota.nowBytes);
  try {
    await answerYappStorageQuota(hash, gate.quota.nowBytes);
  } catch {
    // The UI remembers it too; a failed host write asks again next open.
  }
  if (asked === open) void openAfterPermissions(open);
}

/** Cancel on any gate: nothing loads, and no trust or permission answer is remembered. */
export function cancelWebxdcGate(): void {
  asked = null;
  webxdcStore.setState({ gate: null });
}

export function setWebxdcRunnerPhase(instance: string, phase: WebxdcRunnerPhase, errorCode: string | null = null): void {
  const runner = webxdcStore.getState().runner;
  if (runner === null || runner.instance.instance !== instance) {
    if (phase === "stopped") dismissBubble(instance);
    return;
  }
  webxdcStore.setState({ runner: { ...runner, phase, errorCode } });
}

/** An open the host refused because the system WebView is too old: every card says so from now on. */
export function markWebxdcWebviewOutdated(): void {
  webxdcStore.setState({ available: false, unavailableCode: WEBVIEW_OUTDATED });
}

export function retryWebxdcOpen(): void {
  const runner = webxdcStore.getState().runner;
  if (runner === null) return;
  // Read the row again first: a pin upgrade in the same epoch may have replaced its hash.
  void refreshWebxdcChat(runner.chat, runner.instance).then(() => {
    const current = webxdcStore.getState().runner;
    if (current === null || current.instance.instance !== runner.instance.instance) return;
    webxdcStore.setState({
      runner: { ...current, phase: "opening", errorCode: null, attempt: current.attempt + 1 },
    });
  });
}

/**
 * The host refused because the row's hash no longer matches the one the gate trusted: read the row
 * again. A new hash puts the changed card in front of the pane; if the row still reads the old hash
 * the pane stays failed with the typed refusal.
 */
export async function handleWebxdcBundleChanged(): Promise<void> {
  const runner = webxdcStore.getState().runner;
  if (runner === null) return;
  await refreshWebxdcChat(runner.chat, runner.instance);
  const current = webxdcStore.getState().runner;
  if (current === null || current.instance.instance !== runner.instance.instance) return;
  if (current.instance.bundleHash === runner.instance.bundleHash) {
    setWebxdcRunnerPhase(runner.instance.instance, "failed", "webxdc_bundle_changed");
  }
}

/** The pane is gone: the host view is closed by the caller. */
export function clearWebxdcRunner(): void {
  const runner = webxdcStore.getState().runner;
  webxdcStore.setState({ runner: null });
  if (runner !== null) void refreshWebxdcChat(runner.chat, runner.instance);
}

export function openWebxdcInfo(instance: string, chat: WebxdcChat, addedBy: string): void {
  webxdcStore.setState({ info: { instance, chat, addedBy } });
}

export function closeWebxdcInfo(): void {
  webxdcStore.setState({ info: null });
}

export function openWebxdcAdd(
  chat: WebxdcChat,
  { source = "official", resetState = false }: { source?: YappPickerSource; resetState?: boolean } = {},
): void {
  webxdcStore.setState((state) => (
    { addTo: chat, addOpening: state.addOpening + 1, addSource: source, addPin: { resetState } }
  ));
}

export function closeWebxdcAdd(): void {
  webxdcStore.setState({ addTo: null });
}

/**
 * Lets go of everything held of the chats in `keys` as their lock closes: the open being answered,
 * App info, Add app, and the rows the cards and the pinned strip read. A running app
 * is the host's to close (`WebxdcHost`).
 */
export function forgetWebxdcChats(keys: ReadonlySet<ChatKey>): void {
  const holds = (chat: WebxdcChat | undefined) => chat !== undefined && keys.has(webxdcChatLockKey(chat));
  const state = webxdcStore.getState();
  if (holds(asked?.request.chat) || holds(state.gate?.request.chat)) cancelWebxdcGate();
  webxdcStore.setState({
    ...(holds(state.info?.chat) ? { info: null } : {}),
    ...(holds(state.addTo ?? undefined) ? { addTo: null } : {}),
    instances: new Map([...state.instances].filter(([peer]) => !keys.has(`dm:${peer}`))),
    channelApps: new Map([...state.channelApps].filter(([, app]) => app === null || !keys.has(`group:${app.roomId}`))),
  });
}

/** Show the confirm sheet for an add link; nothing is fetched before the person agrees. */
export function openYappLinkAdd(src: string): void {
  webxdcStore.setState({ linkAdd: src });
}

export function closeYappLinkAdd(): void {
  webxdcStore.setState({ linkAdd: null });
}
