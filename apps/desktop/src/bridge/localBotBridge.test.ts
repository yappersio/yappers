import { invoke } from "@tauri-apps/api/core";
import { beforeEach, describe, expect, it, vi } from "vitest";

import {
  localBotControl, localBotCreate, localBotDelete, localBotInstall, localBotList, localBotLogs,
  localBotOwnerApprove, localBotPairCode, localBotPendingOwners, localBotScriptPick,
} from "./localBotBridge";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));

const call = vi.mocked(invoke);
const name = "echo";
const account = "a".repeat(64);

beforeEach(() => { call.mockReset(); });

describe("local bot host", () => {
  it("keeps unreadable rows and distinguishes supervisor state from intended state", async () => {
    call.mockResolvedValue({ bots: [
      { name, status: { account, shouldRun: true, host: { running: false }, script: { kind: "package" } } },
      { name: "closed", status: { error: "locked" } },
      { name: "broken", status: null },
    ] });
    expect(await localBotList()).toEqual([
      { name, status: { account, shouldRun: true, running: false, script: "package" } },
      { name: "closed", status: null },
      { name: "broken", status: null },
    ]);
    expect(call).toHaveBeenCalledWith("local_bot_list");
  });

  it("leaves paths and package confirmation to native dialogs and honors cancellation", async () => {
    call.mockResolvedValueOnce({ name, account }).mockResolvedValueOnce({ set: false })
      .mockResolvedValueOnce({ installed: true }).mockResolvedValueOnce({});
    await localBotCreate(name);
    expect(await localBotScriptPick(name)).toBe(false);
    expect(await localBotInstall(name, "github:o/r")).toBe(true);
    await localBotDelete(name);
    expect(call.mock.calls).toEqual([
      ["local_bot_create", { name }],
      ["local_bot_script_pick", { name }],
      ["local_bot_install", { name, source: "github:o/r" }],
      ["local_bot_delete", { name }],
    ]);
  });

  it("controls by local name, including the targeted room invite", async () => {
    call.mockResolvedValue({});
    for (const kind of ["start", "stop", "restart"] as const) {
      await localBotControl(name, { kind });
      expect(call).toHaveBeenLastCalledWith("local_bot_control", { name, command: { kind } });
    }
    const command = { kind: "join_space", invite: "link", mode: "mirror" } as const;
    await localBotControl(name, command);
    expect(call).toHaveBeenLastCalledWith("local_bot_control", { name, command });
    call.mockResolvedValue({ lines: ["<script>", ""] });
    expect(await localBotLogs(name)).toEqual(["<script>", ""]);
    expect(call).toHaveBeenLastCalledWith("local_bot_control", {
      name, command: { kind: "logs_tail", lines: 100 },
    });
  });

  it("shows only the pairing token and asks native approval for the pending account", async () => {
    const code = "yappers-bot-pair:ABC-xyz_123";
    const words = "alpha bravo charlie delta";
    call.mockResolvedValueOnce({ shown: false })
      .mockResolvedValueOnce({ shown: true, text: `Instructions\n\n${code}\n\nCode words: ...` })
      .mockResolvedValueOnce({ pending: [{ account, words, requested_at_ms: 1 }] })
      .mockResolvedValueOnce({ approved: false });
    expect(await localBotPairCode(name)).toBeNull();
    expect(await localBotPairCode(name)).toBe(code);
    expect(await localBotPendingOwners(name)).toEqual([{ account, words }]);
    expect(await localBotOwnerApprove(name, account)).toBe(false);
    expect(call).toHaveBeenNthCalledWith(3, "local_bot_control", { name, command: { kind: "owner_list" } });
    expect(call).toHaveBeenLastCalledWith("local_bot_owner_approve", { name, account });
  });

  it("refuses malformed dialog results and owner requests", async () => {
    call.mockResolvedValueOnce({ installed: "no" }).mockResolvedValueOnce({ pending: [{ words: "x" }] });
    await expect(localBotInstall(name, "github:o/r")).rejects.toThrow();
    await expect(localBotPendingOwners(name)).rejects.toThrow();
  });
});
