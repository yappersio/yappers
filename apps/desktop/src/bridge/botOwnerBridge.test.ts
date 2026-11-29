import { invoke } from "@tauri-apps/api/core";
import { beforeEach, describe, expect, it, vi } from "vitest";

import {
  botOwnerBots,
  botOwnerConfirm,
  botOwnerControl,
  botOwnerEnterCode,
  botOwnerIssueCode,
  botOwnerUnpair,
} from "./botOwnerBridge";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));

const BOT = "1".repeat(64);
const WORDS = ["alpha", "bravo", "charlie", "delta"];

beforeEach(() => {
  vi.mocked(invoke).mockReset();
});

describe("My bots", () => {
  it("lists owned bots, pairings and confirmations", async () => {
    vi.mocked(invoke).mockResolvedValue({
      bots: [{ account: BOT, name: "Helper", grantedAtMs: 12 }],
      pairing: [],
      confirm: [{ bot: BOT, words: WORDS }],
    });
    const bots = await botOwnerBots();
    expect(invoke).toHaveBeenCalledWith("bot_owner_bots");
    expect(bots.bots[0]?.name).toBe("Helper");
    expect(bots.confirm[0]?.words).toEqual(WORDS);
  });

  it("rejects a confirmation without four words", async () => {
    vi.mocked(invoke).mockResolvedValue({
      bots: [], pairing: [], confirm: [{ bot: BOT, words: ["one"] }],
    });
    await expect(botOwnerBots()).rejects.toThrow();
  });

  it("enters a code and keeps the waiting states", async () => {
    vi.mocked(invoke).mockResolvedValue({ bot: BOT, words: WORDS, state: "waiting_approval" });
    await expect(botOwnerEnterCode("code")).resolves.toEqual({
      bot: BOT, words: WORDS, state: "waiting_approval",
    });
  });

  it("issues, confirms and unpairs with the one command each", async () => {
    vi.mocked(invoke)
      .mockResolvedValueOnce({ code: "c", words: WORDS, expiresAtMs: 7 })
      .mockResolvedValueOnce({})
      .mockResolvedValueOnce({});
    await botOwnerIssueCode();
    await botOwnerConfirm(BOT);
    await botOwnerUnpair(BOT);
    expect(invoke).toHaveBeenNthCalledWith(1, "bot_owner_issue_code");
    expect(invoke).toHaveBeenNthCalledWith(2, "bot_owner_confirm", { bot: BOT });
    expect(invoke).toHaveBeenNthCalledWith(3, "bot_owner_unpair", { bot: BOT });
  });
});

describe("owner control", () => {
  it("passes the command through and reads the answer", async () => {
    vi.mocked(invoke).mockResolvedValue({ space: "2".repeat(64), mode: "standard" });
    const answer = await botOwnerControl(BOT, { kind: "join_space", invite: "x" });
    expect(answer.space).toBe("2".repeat(64));
    expect(invoke).toHaveBeenCalledWith("bot_owner_control", {
      bot: BOT, command: { kind: "join_space", invite: "x" },
    });
  });

  it("rejects an answer that is not an object", async () => {
    vi.mocked(invoke).mockResolvedValue("no");
    await expect(botOwnerControl(BOT, { kind: "status" })).rejects.toThrow();
  });
});
