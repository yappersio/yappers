import { invoke } from "@tauri-apps/api/core";
import { beforeEach, describe, expect, it, vi } from "vitest";

import {
  aiStopEverywhere, localBotMcpAudit, localBotMcpDecide, localBotMcpDirectory, localBotMcpEnable,
  localBotMcpFolderPick,
  localBotMcpSet, localBotMcpStatus, parseAuditLine, type McpSwitches,
} from "./localBotMcpBridge";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));

const call = vi.mocked(invoke);
const name = "echo";
const off = { include: [], exclude: [] };
const grants = {
  read: { include: [{ kind: "space", space: "ab" }], exclude: [{ kind: "channel", space: "ab", channel: "cd" }] },
  wake: { include: [{ kind: "role", space: "ab", role: "ef" }, { kind: "all_dms" }] },
  send: off, send_file: off, yapps: off, create_yapp: off,
  owner_read: { include: [{ kind: "dm", account: "b" }], exclude: [] },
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
    owner_account: "a".repeat(64),
    owner_reply_ask_first: true,
    create_yapp_ask_first: true,
  },
  badge: false,
  url: "http://127.0.0.1:9/mcp",
  listener: { state: "listening", port: 9 },
  approvals: [{
    approval_id: "x1", tool: "send_user_dm", targets: { account: "b", text: "hi" },
    reason: null, created_at_ms: 1, expires_at_ms: 2,
  }],
  ...extra,
});

const switches: McpSwitches = {
  grants: Object.fromEntries(Object.keys(grants).map((key) => [key, off])) as unknown as McpSwitches["grants"],
  wakeMentionsOnly: false, historyDays: null, allChannels: true, approvalDestructive: true,
  fileFolders: [], ownerReplyAskFirst: true, createYappAskFirst: true, ownerAccount: "",
};


beforeEach(() => { call.mockReset(); });

describe("local bot AI connection", () => {
  it("reads the status and refuses a malformed one", async () => {
    call.mockResolvedValueOnce(status());
    const read = await localBotMcpStatus(name);
    expect(read.settings.file_folders).toEqual(["/home/a"]);
    expect(read.approvals[0].targets.text).toBe("hi");
    expect(read.settings.grants.read.exclude).toEqual([{ kind: "channel", space: "ab", channel: "cd" }]);
    expect(read.settings.grants.wake.exclude).toEqual([]);
    expect(read.settings.grants.owner_read.include).toEqual([{ kind: "dm", account: "b" }]);
    expect(call).toHaveBeenCalledWith("local_bot_mcp_status", { name });
    call.mockResolvedValueOnce(status({ enabled: "yes" }));
    await expect(localBotMcpStatus(name)).rejects.toBeInstanceOf(TypeError);
    call.mockResolvedValueOnce(status({ listener: { state: "weird" } }));
    await expect(localBotMcpStatus(name)).rejects.toBeInstanceOf(TypeError);
  });

  it("refuses a grant with an unknown or malformed target", async () => {
    const withRead = (read: unknown) => status({
      settings: { ...status().settings, grants: { ...grants, read } },
    });
    call.mockResolvedValueOnce(withRead({ include: [{ kind: "everyone" }] }));
    await expect(localBotMcpStatus(name)).rejects.toBeInstanceOf(TypeError);
    call.mockResolvedValueOnce(withRead({ include: [{ kind: "channel", space: "ab" }] }));
    await expect(localBotMcpStatus(name)).rejects.toBeInstanceOf(TypeError);
    call.mockResolvedValueOnce(withRead({ exclude: "all_dms" }));
    await expect(localBotMcpStatus(name)).rejects.toThrow();
  });

  it("returns the key from enable and sends the switches as given", async () => {
    call.mockResolvedValueOnce({ token: "ymcp_1", url: null, listener: { state: "down", error: "busy" } });
    expect(await localBotMcpEnable(name)).toEqual({
      token: "ymcp_1", url: null, listener: { state: "down", error: "busy" },
    });
    call.mockResolvedValueOnce(status());
    await localBotMcpSet(name, switches);
    expect(call).toHaveBeenLastCalledWith("local_bot_mcp_set", { name, switches });
  });

  it("honors a cancelled folder picker and reads decisions, audit and stop", async () => {
    call.mockResolvedValueOnce({ added: false });
    expect(await localBotMcpFolderPick(name)).toBeNull();
    call.mockResolvedValueOnce({ added: true, status: status() });
    expect((await localBotMcpFolderPick(name))?.enabled).toBe(true);
    call.mockResolvedValueOnce({ approval_id: "x1", state: "done" });
    expect(await localBotMcpDecide(name, "x1", true)).toEqual({ approval_id: "x1", state: "done" });
    expect(call).toHaveBeenLastCalledWith("local_bot_mcp_decide", { name, id: "x1", approve: true });
    call.mockResolvedValueOnce({ approval_id: "x1", state: "later" });
    await expect(localBotMcpDecide(name, "x1", false)).rejects.toBeInstanceOf(TypeError);
    call.mockResolvedValueOnce({ lines: ["1 mcp enabled"] });
    expect(await localBotMcpAudit(name, 100)).toEqual(["1 mcp enabled"]);
    call.mockResolvedValueOnce({ lines: [1] });
    await expect(localBotMcpAudit(name, 100)).rejects.toBeInstanceOf(TypeError);
    call.mockResolvedValueOnce({ stopped: ["echo"] });
    expect(await aiStopEverywhere()).toEqual(["echo"]);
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

describe("activity lines", () => {
  it("keeps only the time, the tool and the result", () => {
    expect(parseAuditLine(
      '1765612345678 http tool=send_message args=ab12cd34 space=aa channel=c1 own_text="hi there" result=ok ms=12',
    )).toEqual({ timeMs: 1765612345678, what: "send_message", result: "ok" });
    expect(parseAuditLine("1765612345678 mcp enabled"))
      .toEqual({ timeMs: 1765612345678, what: "mcp enabled", result: null });
    expect(parseAuditLine("1765612345678 operator approval=abc decision=refused"))
      .toEqual({ timeMs: 1765612345678, what: "operator", result: "refused" });
    expect(parseAuditLine("garbage")).toBeNull();
  });
});
