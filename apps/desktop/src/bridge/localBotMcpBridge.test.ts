import { invoke } from "@tauri-apps/api/core";
import { beforeEach, describe, expect, it, vi } from "vitest";

import {
  aiStopEverywhere, localBotMcpAudit, localBotMcpDecide, localBotMcpDirectory, localBotMcpEnable,
  localBotMcpFolderPick,
  localBotMcpSet, localBotMcpStatus, type McpSwitches,
} from "./localBotMcpBridge";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));

const call = vi.mocked(invoke);
const name = "echo";
const account = "a".repeat(64);
const off = { include: [], exclude: [] };
const grants = {
  read: { include: [{ kind: "space", space: "ab" }], exclude: [{ kind: "channel", space: "ab", channel: "cd" }] },
  wake: { include: [{ kind: "role", space: "ab", role: "ef" }, { kind: "all_dms" }] },
  send: off, send_file: off, yapps: off, create_yapp: off,
  owner_read: off,
  owner_reply: off,
};

const status = (extra: Record<string, unknown> = {}) => ({
  enabled: true,
  tokenCreatedAtMs: 5,
  settings: {
    history_days: 7,
    all_channels: true,
    extra_channels: [],
    approval_destructive: true,
    grants,
    wake_mentions_only: true,
    file_folders: ["/home/a"],
    create_yapp_ask_first: true,
  },
  account,
  ownerPolicy: {
    read: { include: [{ kind: "dm", account: "b" }], exclude: [] },
    reply: off, historyDays: 7, replyAskFirst: true, myYapps: false,
  },
  badge: false,
  url: "http://127.0.0.1:9/mcp",
  listener: { state: "listening", port: 9 },
  approvals: [{
    approval_id: "x1", tool: "send_user_dm", targets: { account: "b" },
    reason: null, created_at_ms: 1, expires_at_ms: 2,
  }],
  ...extra,
});

const switches: McpSwitches = {
  grants: Object.fromEntries(Object.keys(grants).map((key) => [key, off])) as unknown as McpSwitches["grants"],
  wakeMentionsOnly: false, historyDays: null, allChannels: true, approvalDestructive: true,
  fileFolders: [], createYappAskFirst: true,
};


beforeEach(() => { call.mockReset(); });

describe("local bot AI connection", () => {
  it("reads the status and refuses a malformed one", async () => {
    call.mockResolvedValueOnce(status());
    const read = await localBotMcpStatus(name, account);
    expect(read.settings.file_folders).toEqual(["/home/a"]);
    expect(read.approvals[0].targets).toEqual({ account: "b" });
    expect(read.settings.grants.read.exclude).toEqual([{ kind: "channel", space: "ab", channel: "cd" }]);
    expect(read.settings.grants.wake.exclude).toEqual([]);
    expect(read.ownerPolicy?.read.include).toEqual([{ kind: "dm", account: "b" }]);
    expect(call).toHaveBeenCalledWith("local_bot_mcp_status", { name, account });
    call.mockResolvedValueOnce(status({ enabled: "yes" }));
    await expect(localBotMcpStatus(name, account)).rejects.toBeInstanceOf(TypeError);
    call.mockResolvedValueOnce(status({ listener: { state: "weird" } }));
    await expect(localBotMcpStatus(name, account)).rejects.toBeInstanceOf(TypeError);
  });

  it("keeps approvals and bot status when the personal document is unreadable", async () => {
    call.mockResolvedValueOnce(status({ ownerPolicy: null }));
    const read = await localBotMcpStatus(name, account);
    expect(read.ownerPolicy).toBeNull();
    expect(read.enabled).toBe(true);
    expect(read.approvals[0].approval_id).toBe("x1");
    call.mockResolvedValueOnce(status({ ownerPolicy: undefined }));
    await expect(localBotMcpStatus(name, account)).rejects.toThrow("AI personal access is invalid");
  });

  it("refuses a grant with an unknown or malformed target", async () => {
    const withRead = (read: unknown) => status({
      settings: { ...status().settings, grants: { ...grants, read } },
    });
    call.mockResolvedValueOnce(withRead({ include: [{ kind: "everyone" }] }));
    await expect(localBotMcpStatus(name, account)).rejects.toBeInstanceOf(TypeError);
    call.mockResolvedValueOnce(withRead({ include: [{ kind: "channel", space: "ab" }] }));
    await expect(localBotMcpStatus(name, account)).rejects.toBeInstanceOf(TypeError);
    call.mockResolvedValueOnce(withRead({ exclude: "all_dms" }));
    await expect(localBotMcpStatus(name, account)).rejects.toThrow();
  });

  it("returns the key from enable and sends the switches as given", async () => {
    call.mockResolvedValueOnce({ token: "ymcp_1", tokenCreatedAtMs: 2, url: null, listener: { state: "down", error: "busy" } });
    expect(await localBotMcpEnable(name)).toEqual({
      token: "ymcp_1", tokenCreatedAtMs: 2, url: null, listener: { state: "down", error: "busy" },
    });
    call.mockResolvedValueOnce(null);
    expect(await localBotMcpSet(name, switches)).toBeUndefined();
    expect(call).toHaveBeenLastCalledWith("local_bot_mcp_set", { name, switches });
  });

  it("honors a cancelled folder picker and reads decisions, audit and stop", async () => {
    call.mockResolvedValueOnce({ added: false });
    expect(await localBotMcpFolderPick(name)).toBe(false);
    call.mockResolvedValueOnce({ added: true });
    expect(await localBotMcpFolderPick(name)).toBe(true);
    const labels = { approve: "Approve", cancel: "Cancel", recipient: "Recipient", draft: "Agent draft" };
    call.mockResolvedValueOnce({ approval_id: "x1", state: "done" });
    expect(await localBotMcpDecide(name, "x1", true, labels)).toEqual({ approval_id: "x1", state: "done" });
    expect(call).toHaveBeenLastCalledWith("local_bot_mcp_decide", { name, id: "x1", approve: true, labels });
    call.mockResolvedValueOnce({ approval_id: "x1", state: "cancelled" });
    expect((await localBotMcpDecide(name, "x1", true, labels)).state).toBe("cancelled");
    call.mockResolvedValueOnce({ approval_id: "x1", state: "later" });
    await expect(localBotMcpDecide(name, "x1", false, labels)).rejects.toBeInstanceOf(TypeError);
    const entry = { timeMs: 1, what: "send_user_dm", result: "ok" };
    call.mockResolvedValueOnce({ entries: [{ ...entry, own_text: "TEST draft" }] });
    expect(await localBotMcpAudit(name, 100, account)).toEqual([entry]);
    call.mockResolvedValueOnce({ lines: ["1 http tool=send_user_dm own_text=private"] });
    await expect(localBotMcpAudit(name, 100, account)).rejects.toThrow("AI activity is invalid");
    const partial = { stopped: ["echo"], failed: [{ bot: "other", code: "internal" }] };
    call.mockResolvedValueOnce(partial);
    expect(await aiStopEverywhere()).toEqual(partial);
    expect(call).toHaveBeenLastCalledWith("ai_stop_everywhere");
  });
});

describe("the bot's directory", () => {
  it("reads the bot's Spaces, channels, roles and friends, and refuses a malformed answer", async () => {
    call.mockResolvedValueOnce({
      spaces: [{ space: "aa", name: "Garden", channels: [{ channel: "c1", name: "general", private: false }],
        roles: [{ role: "r1", name: "Mods" }] }],
      friends: [{ account: "b1", name: "Alice" }],
    });
    expect(await localBotMcpDirectory(name)).toEqual({
      spaces: [{ id: "aa", name: "Garden", channels: [{ id: "c1", name: "general" }],
        roles: [{ id: "r1", name: "Mods" }] }],
      people: [{ account: "b1", name: "Alice" }],
    });
    expect(call).toHaveBeenLastCalledWith("local_bot_mcp_directory", { name });
    call.mockResolvedValueOnce({ spaces: [{ name: "x" }], friends: [] });
    await expect(localBotMcpDirectory(name)).rejects.toThrow(TypeError);
  });
});
