import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { closeChatLock, getChatLockStatus, type ChatLockStatus } from "../../bridge/chatLockBridge";
import type { ChatKey } from "../groups/chatModel";
import { purgeChatLockTraces } from "./chatLockPurge";
import { chatLockRouteChanged, chatLockRouteKeepsSession, startChatLockRuntime } from "./chatLockRuntime";
import { chatLockHiddenFor, chatLockStore } from "./chatLockStore";

vi.mock("../../bridge/chatLockBridge", () => ({
  closeChatLock: vi.fn(), followChatLock: vi.fn(() => () => undefined), getChatLockStatus: vi.fn(), touchChatLock: vi.fn(),
}));
vi.mock("./chatLockPurge", () => ({ purgeChatLockTraces: vi.fn() }));

const DM = `dm:${"a".repeat(64)}` as const;
const GROUP = `group:${"b".repeat(64)}` as const;
const KEYS: ReadonlySet<ChatKey> = new Set([DM, GROUP]);

describe("the chat-lock route model", () => {
  it("keeps the session on the Locked list and a locked chat, and closes it elsewhere", () => {
    const list = "/messages/classic";
    expect(chatLockRouteKeepsSession(list, true, KEYS)).toBe(true);
    expect(chatLockRouteKeepsSession(list, false, KEYS)).toBe(false);
    expect(chatLockRouteKeepsSession(`/messages/classic/${DM.slice(3)}`, false, KEYS)).toBe(true);
    expect(chatLockRouteKeepsSession(`/messages/groups/${GROUP.slice(6)}`, false, KEYS)).toBe(true);
    expect(chatLockRouteKeepsSession("/settings/privacy", true, KEYS)).toBe(false);
  });
});

describe("following the chat lock", () => {
  const status = (seq: number, sessionOpen: boolean, locked: ChatKey[] = [DM]): ChatLockStatus => ({
    canLock: true, deviceAuth: false, appPassword: true, entryVisible: true, entryUnread: 0, codeSet: false,
    locked, sessionOpen, seq,
  });
  const ACCOUNT = "c".repeat(64);
  let page: EventTarget & { visibilityState: string };
  let host: EventTarget;
  let stop: () => void;

  beforeEach(() => {
    vi.useFakeTimers();
    page = Object.assign(new EventTarget(), { visibilityState: "visible" });
    host = new EventTarget();
    vi.stubGlobal("document", page);
    vi.stubGlobal("window", host);
    vi.mocked(getChatLockStatus).mockReset();
    vi.mocked(purgeChatLockTraces).mockReset();
    chatLockStore.setState({ status: null, session: null, lockedView: false });
    stop = startChatLockRuntime(ACCOUNT);
  });
  afterEach(() => {
    stop();
    vi.unstubAllGlobals();
    vi.useRealTimers();
  });

  function open(seq = 2) {
    chatLockStore.getState().applyStatus(status(seq - 1, false));
    chatLockStore.getState().applySession({ status: status(seq, true), chats: [DM], entryHidden: false });
  }
  /** Away to another app or tab and back. */
  function comesBack() {
    page.visibilityState = "hidden";
    page.dispatchEvent(new Event("visibilitychange"));
    page.visibilityState = "visible";
    page.dispatchEvent(new Event("visibilitychange"));
    host.dispatchEvent(new Event("focus"));
  }

  it("hides a chat whose closing event was missed once the window comes back, with one read", async () => {
    open();
    vi.mocked(getChatLockStatus).mockResolvedValue(status(3, false));
    comesBack();
    await vi.advanceTimersByTimeAsync(0);
    expect(getChatLockStatus).toHaveBeenCalledTimes(1);
    expect(chatLockHiddenFor(chatLockStore.getState(), DM)).toBe(true);
    expect(purgeChatLockTraces).toHaveBeenCalledExactlyOnceWith(ACCOUNT, new Set([DM]));
    // The session is known to be closed: nothing to ask any more.
    await vi.advanceTimersByTimeAsync(60_000);
    comesBack();
    expect(getChatLockStatus).toHaveBeenCalledTimes(1);
  });

  it("reads again on focus alone and on a later return while the session stays open", async () => {
    open();
    vi.mocked(getChatLockStatus).mockResolvedValue(status(2, true));
    host.dispatchEvent(new Event("focus"));
    await vi.advanceTimersByTimeAsync(5_000);
    comesBack();
    await vi.advanceTimersByTimeAsync(0);
    expect(getChatLockStatus).toHaveBeenCalledTimes(2);
    expect(chatLockStore.getState().session).not.toBeNull();
    expect(purgeChatLockTraces).not.toHaveBeenCalled();
  });

  it("asks nothing while the window is hidden, or once it stopped following", () => {
    open();
    page.visibilityState = "hidden";
    page.dispatchEvent(new Event("visibilitychange"));
    host.dispatchEvent(new Event("focus"));
    stop();
    comesBack();
    expect(getChatLockStatus).not.toHaveBeenCalled();
  });

  it("drops the traces when leaving the route closed the session, and of a chat locked meanwhile", async () => {
    open();
    vi.mocked(closeChatLock).mockResolvedValue(status(3, false));
    chatLockRouteChanged("/people");
    await vi.advanceTimersByTimeAsync(0);
    expect(purgeChatLockTraces).toHaveBeenCalledExactlyOnceWith(ACCOUNT, new Set([DM]));
    chatLockStore.getState().applyStatus(status(4, false, [DM, GROUP]));
    expect(purgeChatLockTraces).toHaveBeenLastCalledWith(ACCOUNT, new Set([GROUP]));
  });
});
