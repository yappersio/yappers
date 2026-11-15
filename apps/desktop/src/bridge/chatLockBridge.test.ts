import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { beforeEach, describe, expect, it, vi } from "vitest";

import {
  CHAT_LOCK_CHANGED_EVENT,
  closeChatLock,
  followChatLock,
  getChatLockStatus,
  listenForChatLock,
  openChatLock,
  openChatLockWithCode,
  parseChatLockSession,
  setChatLock,
  setChatLockCode,
  setChatLockEntryHidden,
} from "./chatLockBridge";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));
vi.mock("@tauri-apps/api/event", () => ({ listen: vi.fn() }));

const PEER = "a".repeat(64);
const KEY = `dm:${PEER}` as const;

function status(overrides: Record<string, unknown> = {}) {
  return {
    canLock: true, deviceAuth: false, appPassword: true, entryVisible: true,
    entryUnread: 0, codeSet: false, locked: [], sessionOpen: false, seq: 1, ...overrides,
  };
}

function session(overrides: Record<string, unknown> = {}) {
  return {
    status: status({ sessionOpen: true }),
    chats: [KEY],
    entryHidden: false,
    ...overrides,
  };
}

type EventHandler = (event: { payload: unknown }) => void;
function lastHandler(): EventHandler {
  const calls = vi.mocked(listen).mock.calls as unknown as [string, EventHandler][];
  const [event, handler] = calls[calls.length - 1];
  expect(event).toBe(CHAT_LOCK_CHANGED_EVENT);
  return handler;
}

beforeEach(() => {
  vi.mocked(invoke).mockReset();
  vi.mocked(invoke).mockResolvedValue(status());
  vi.mocked(listen).mockReset();
  vi.mocked(listen).mockResolvedValue(() => undefined);
});

describe("the chat-lock bridge", () => {
  it("reads the status and refuses an inconsistent gate or a visible entry with no unread", async () => {
    vi.mocked(invoke).mockResolvedValue(status());
    await expect(getChatLockStatus()).resolves.toMatchObject({ canLock: true, seq: 1 });
    expect(invoke).toHaveBeenCalledWith("chat_lock_status", {});

    vi.mocked(invoke).mockResolvedValue(status({ canLock: false }));
    await expect(getChatLockStatus()).rejects.toThrow();
    vi.mocked(invoke).mockResolvedValue(status({ entryUnread: null, entryVisible: true }));
    await expect(getChatLockStatus()).rejects.toThrow();
  });

  it("asks the platform again only when the settings page asks for it", async () => {
    await getChatLockStatus(true);
    expect(invoke).toHaveBeenLastCalledWith("chat_lock_status", { refreshDeviceAuth: true });
  });

  it("opens with the platform prompt or the password and validates the session's keys", async () => {
    vi.mocked(invoke).mockResolvedValue(session());
    await expect(openChatLock({ reason: "Open your locked chats", usePassword: false }))
      .resolves.toMatchObject({ chats: [KEY], entryHidden: false });
    expect(invoke).toHaveBeenLastCalledWith("chat_lock_open", {
      password: null,
      copy: { reason: "Open your locked chats", usePassword: false },
    });

    await openChatLock({ reason: "r", usePassword: true }, "pass");
    expect(invoke).toHaveBeenLastCalledWith("chat_lock_open", {
      password: "pass", copy: { reason: "r", usePassword: true },
    });

    expect(() => parseChatLockSession({ ...session(), chats: ["dm:short"] })).toThrow();
    expect(() => parseChatLockSession({ ...session(), status: status() })).toThrow();
  });

  it("passes the secret code, the lock state and the hidden entry through", async () => {
    vi.mocked(invoke).mockResolvedValue(session());
    await openChatLockWithCode("kilit-1234");
    expect(invoke).toHaveBeenLastCalledWith("chat_lock_open_with_code", { code: "kilit-1234" });
    await setChatLockCode("kilit-1234");
    expect(invoke).toHaveBeenLastCalledWith("chat_lock_set_code", { code: "kilit-1234" });
    await setChatLockEntryHidden(true);
    expect(invoke).toHaveBeenLastCalledWith("chat_lock_set_entry_hidden", { hidden: true });

    vi.mocked(invoke).mockResolvedValue(status());
    await setChatLock(KEY, true, { reason: "r", usePassword: false });
    expect(invoke).toHaveBeenLastCalledWith("chat_lock_set", {
      chat: KEY, locked: true, password: null, copy: { reason: "r", usePassword: false },
    });
    await closeChatLock();
    expect(invoke).toHaveBeenLastCalledWith("chat_lock_close");
  });

  it("hands on well-formed events and ignores an older seq", async () => {
    const seen: number[] = [];
    const stop = followChatLock((value) => seen.push(value.seq));
    await Promise.resolve();
    const handler = lastHandler();
    handler({ payload: status({ seq: 3 }) });
    handler({ payload: status({ seq: 2 }) });
    handler({ payload: { bad: true } });
    expect(seen).toEqual([3]);
    stop();
  });

  it("listens on the same event the backend sends", async () => {
    vi.mocked(listen).mockResolvedValue(() => undefined);
    const seen: number[] = [];
    await listenForChatLock((value) => seen.push(value.seq));
    lastHandler()({ payload: status({ seq: 7 }) });
    expect(seen).toEqual([7]);
  });
});
