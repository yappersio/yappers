import { invoke } from "@tauri-apps/api/core";
import { beforeEach, describe, expect, it, vi } from "vitest";

import { botAddPreview, botAddRequest } from "./botAddBridge";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));

const BOT = "1".repeat(64);
const SPACE = "2".repeat(64);

beforeEach(() => {
  vi.mocked(invoke).mockReset();
});

describe("botAddPreview", () => {
  it("reads the card without sending an add request", async () => {
    vi.mocked(invoke).mockResolvedValue({
      bot: BOT, name: "Helper", about: "Answers", avatarPng: "AAAA", automated: true,
      commands: [{ name: "echo", description: "Repeat" }], policy: "public", mirrorAllowed: false,
    });
    const card = await botAddPreview("ABCDE-FGHJK");
    expect(invoke).toHaveBeenCalledWith("bot_add_preview", { code: "ABCDE-FGHJK" });
    expect(card.name).toBe("Helper");
    expect(card.commands[0]?.name).toBe("echo");
  });

  it("rejects a card with an unknown policy or a missing command field", async () => {
    vi.mocked(invoke).mockResolvedValue({
      bot: BOT, name: "Helper", about: null, avatarPng: null, automated: true,
      commands: [{ name: "echo" }], policy: "everyone", mirrorAllowed: false,
    });
    await expect(botAddPreview("ABCDE-FGHJK")).rejects.toThrow();
  });
});

describe("botAddRequest", () => {
  it("sends the room, mode and the bot the card showed", async () => {
    vi.mocked(invoke).mockResolvedValue({ outcome: "joined", detail: "joined" });
    await expect(botAddRequest("ABCDE-FGHJK", SPACE, "standard", BOT)).resolves.toEqual({
      outcome: "joined",
      detail: "joined",
    });
    expect(invoke).toHaveBeenCalledWith("bot_add_request", {
      code: "ABCDE-FGHJK", spaceId: SPACE, mode: "standard", expectedBot: BOT,
    });
  });

  it("keeps every closed refusal", async () => {
    vi.mocked(invoke).mockResolvedValue({ outcome: "owners_only", detail: "owners" });
    await expect(botAddRequest("ABCDE-FGHJK", SPACE, "standard", BOT)).resolves.toEqual({
      outcome: "owners_only",
      detail: "owners",
    });
    vi.mocked(invoke).mockResolvedValue({ outcome: "something_else", detail: "?" });
    await expect(botAddRequest("ABCDE-FGHJK", SPACE, "standard", BOT)).rejects.toThrow();
  });
});
