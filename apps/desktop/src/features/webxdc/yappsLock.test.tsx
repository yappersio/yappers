// What the Yapps hold of a chat leaves with its lock: the open question, App info, Add app, the rows
// of My Yapps, the pinned pages and the drafts; and an answer read before the lock brings none back.

import { act } from "react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";

import type { ConversationMessageSnapshot } from "../../bridge/backend";
import type { ChatLockStatus } from "../../bridge/chatLockBridge";
import { listMyYappSessions, type MyYappSession } from "../../bridge/myYappSessionsBridge";
import type { ScopedMessage } from "../../bridge/scopedMessageDto";
import { webxdcInstances, webxdcManifest, type WebxdcDraftEvent, type WebxdcInstance } from "../../bridge/webxdcBridge";
import { installMiniDom } from "../../test/miniDom";
import { purgeChatLockTraces } from "../chatLock/chatLockPurge";
import { chatLockHiddenFor, chatLockStore } from "../chatLock/chatLockStore";
import type { ChatKey } from "../groups/chatModel";
import { useHistoryRequestUi } from "../messages/historyRequest/ui";
import { channelPinnedPage, dmPinnedPage, rememberChannelPinnedPage, rememberDmPinnedPage, resetPinnedYappsCache } from "./pinnedYappsCache";
import { useMySessions, type MySessions } from "./useMySessions";
import { peekWebxdcDraft, receiveWebxdcDraft } from "./webxdcDraft";
import { openWebxdcAdd, openWebxdcInfo, refreshWebxdcInstances, requestWebxdcOpen, webxdcStore, type WebxdcChat, type WebxdcOpenRequest } from "./webxdcStore";
import { webxdcTrust } from "./webxdcTrust";

vi.mock("../../bridge/notificationBridge", () => ({ clearSystemNotifications: vi.fn(async () => undefined) }));
vi.mock("../../bridge/myYappSessionsBridge", () => ({
  listenMyYappsChanged: vi.fn(async () => () => undefined), listMyYappSessions: vi.fn(),
}));
vi.mock("../../bridge/webxdcBridge", async (original) => ({
  ...(await original<typeof import("../../bridge/webxdcBridge")>()), webxdcInstances: vi.fn(), webxdcManifest: vi.fn(),
}));

const ACCOUNT = "a".repeat(64), PEER = "b".repeat(64), OPEN = "c".repeat(64), GROUP = "9".repeat(64), CHANNEL = "7".repeat(64);
const LOCKED: ChatKey[] = [`dm:${PEER}`, `group:${GROUP}`];
const status = (seq: number, sessionOpen: boolean): ChatLockStatus => ({
  canLock: true, deviceAuth: false, appPassword: true, entryVisible: true, entryUnread: 0, codeSet: false, locked: LOCKED, sessionOpen, seq,
});
const dm = (peerAccountId: string): WebxdcChat => ({ kind: "dm", peerAccountId, name: "Aiko" });
const group: WebxdcChat = { kind: "channel", roomId: GROUP, channelId: CHANNEL, name: "Plans" };
const row = (peer: string) => ({ instance: peer.slice(0, 32), peerAccountId: peer, bundleHash: "e".repeat(64), manifestName: "Chess",
  bundleFileName: "chess.xdc", deliveryId: "1".repeat(32) }) as unknown as WebxdcInstance;
const request = (chat: WebxdcChat) => ({ instance: row(PEER), chat, selfName: "Me", senderName: "Aiko", bundle: {} }) as unknown as WebxdcOpenRequest;

/** Closes the session as the host's event does: the status, then the purge its follower runs. */
function lock(seq = 2) {
  chatLockStore.getState().applyStatus(status(seq, false));
  purgeChatLockTraces(ACCOUNT, new Set(LOCKED));
}

beforeEach(() => {
  installMiniDom();
  chatLockStore.setState({ status: status(1, true), session: null });
  webxdcStore.setState({ ...webxdcStore.getInitialState(), accountId: ACCOUNT }, true);
  resetPinnedYappsCache();
});
afterEach(() => {
  chatLockStore.setState({ status: null, session: null });
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
});

it.each([["a direct chat", dm(PEER)], ["a group", group]] as const)("takes the dialogs of %s", (_name, chat) => {
  webxdcStore.setState({ gate: { request: request(chat), step: "trust", changed: false, official: false } });
  openWebxdcInfo("x", chat, "Aiko");
  openWebxdcAdd(chat);
  useHistoryRequestUi.getState().show(ACCOUNT, PEER, "Aiko");
  lock();
  expect(webxdcStore.getState()).toMatchObject({ gate: null, info: null, addTo: null });
  expect(useHistoryRequestUi.getState().open).toBeNull();
});

it("leaves the dialogs of another chat", () => {
  openWebxdcInfo("x", dm(OPEN), "Ken");
  openWebxdcAdd(dm(OPEN));
  lock();
  expect(webxdcStore.getState().info).not.toBeNull();
  expect(webxdcStore.getState().addTo).not.toBeNull();
});

it("opens nothing when the permissions of a locked chat's Yapp are answered late", async () => {
  vi.spyOn(webxdcTrust, "introAccepted").mockReturnValue(true);
  vi.spyOn(webxdcTrust, "isTrusted").mockReturnValue(true);
  let answer!: () => void;
  vi.mocked(webxdcManifest).mockReturnValue(new Promise((resolve) => { answer = () => resolve({ permissions: ["notifications"] } as never); }));
  requestWebxdcOpen(request(dm(PEER)));
  lock();
  answer();
  for (let turn = 0; turn < 20; turn += 1) await Promise.resolve();
  expect(webxdcStore.getState()).toMatchObject({ gate: null, runner: null });
});

it("drops the rows, pinned pages and drafts, and takes no late answer", async () => {
  const text = { text: "MARKER" };
  const drafts = [{ kind: "dm", peerAccountId: PEER }, { kind: "space", spaceId: GROUP, channelId: CHANNEL }, { kind: "dm", peerAccountId: OPEN }] as const;
  for (const target of drafts) receiveWebxdcDraft({ instance: "x", target, text: "hi", selection: null } as unknown as WebxdcDraftEvent);
  rememberDmPinnedPage(PEER, [text as unknown as ConversationMessageSnapshot]);
  rememberDmPinnedPage(OPEN, [text as unknown as ConversationMessageSnapshot]);
  rememberChannelPinnedPage(`${GROUP}:${CHANNEL}`, [text as unknown as ScopedMessage]);
  webxdcStore.setState({ instances: new Map([[PEER, [row(PEER)]], [OPEN, [row(OPEN)]]]) });
  let answer!: (rows: WebxdcInstance[]) => void;
  vi.mocked(webxdcInstances).mockReturnValue(new Promise((resolve) => { answer = resolve; }));
  const reading = refreshWebxdcInstances(PEER);
  lock();
  answer([row(PEER)]);
  await reading;
  rememberDmPinnedPage(PEER, [text as unknown as ConversationMessageSnapshot]);
  rememberChannelPinnedPage(`${GROUP}:${CHANNEL}`, [text as unknown as ScopedMessage]);
  expect([...webxdcStore.getState().instances.keys()]).toEqual([OPEN]);
  expect(dmPinnedPage(PEER)).toBeUndefined();
  expect(channelPinnedPage(`${GROUP}:${CHANNEL}`)).toBeUndefined();
  expect(dmPinnedPage(OPEN)).toHaveLength(1);
  expect(drafts.map((target) => peekWebxdcDraft(target) !== null)).toEqual([false, false, true]);
});

it("takes a locked chat's rows out of My Yapps at once, also from a read that began before", async () => {
  const session = (peer: string) => ({ instance: peer, place: { kind: "dm", peerAccountId: peer } }) as unknown as MyYappSession;
  const answers: ((page: { sessions: MyYappSession[]; next: null }) => void)[] = [];
  vi.mocked(listMyYappSessions).mockImplementation(() => new Promise((resolve) => { answers.push(resolve as never); }));
  const { createRoot } = await import("react-dom/client");
  const container = document.createElement("div");
  const root = createRoot(container);
  let list!: MySessions;
  function List() { list = useMySessions(true); return null; }
  await act(async () => root.render(<List />));
  const both = { sessions: [session(PEER), session(OPEN)], next: null };
  await act(async () => answers[0]!(both));
  expect(list.sessions).toHaveLength(2);
  await act(async () => lock());
  expect(list.sessions.map((entry) => entry.instance)).toEqual([OPEN]);
  expect(chatLockHiddenFor(chatLockStore.getState(), `dm:${PEER}`)).toBe(true);
  // The read the lock started itself may still carry a row the host answered a moment too early.
  await act(async () => answers[1]!(both));
  expect(list.sessions.map((entry) => entry.instance)).toEqual([OPEN]);
  // An unlock reads the list again.
  await act(async () => chatLockStore.getState().applyStatus(status(3, true)));
  await act(async () => answers[2]!(both));
  expect(list.sessions).toHaveLength(2);
  await act(async () => root.unmount());
});
