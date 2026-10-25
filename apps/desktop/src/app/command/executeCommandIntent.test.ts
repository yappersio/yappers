import { describe, expect, it, vi } from "vitest";

import { executeCommandIntent } from "./executeCommandIntent";

describe("command message handoff", () => {
  it("opens ordinary message actions in the inbox", () => {
    const navigate = vi.fn();
    executeCommandIntent({ kind: "open-message", accountId: "peer-a" }, "account-a", navigate, vi.fn(), vi.fn());
    expect(navigate).toHaveBeenCalledWith("/messages/classic/peer-a", { state: { accountId: "account-a" } });
  });

});

describe("command shell actions", () => {
  function actions() {
    return {
      openSpace: vi.fn(),
      openConversation: vi.fn(),
      joinVoice: vi.fn(),
      leaveVoice: vi.fn(),
      toggleMute: vi.fn(),
      switchExperience: vi.fn(),
      openShortcuts: vi.fn(),
    };
  }

  it("travels to Spaces, channels and conversations through the shell's portals", () => {
    const navigate = vi.fn();
    const shell = actions();
    const run = (intent: Parameters<typeof executeCommandIntent>[0]) =>
      executeCommandIntent(intent, "account-a", navigate, vi.fn(), vi.fn(), shell);
    run({ kind: "open-space", spaceId: "space-a" });
    run({ kind: "open-channel", spaceId: "space-a", channelId: "channel-b" });
    run({ kind: "open-message", accountId: "peer-a" });
    expect(shell.openSpace).toHaveBeenNthCalledWith(1, "space-a", null);
    expect(shell.openSpace).toHaveBeenNthCalledWith(2, "space-a", "channel-b");
    expect(shell.openConversation).toHaveBeenCalledWith("peer-a");
    expect(navigate).not.toHaveBeenCalled();
  });

  it("runs voice, appearance and dialog intents only through the shell", () => {
    const shell = actions();
    const run = (intent: Parameters<typeof executeCommandIntent>[0]) =>
      executeCommandIntent(intent, "account-a", vi.fn(), vi.fn(), vi.fn(), shell);
    run({ kind: "join-voice", spaceId: "space-a", channelId: "lounge" });
    run({ kind: "leave-voice" });
    run({ kind: "toggle-mute" });
    run({ kind: "switch-experience", experience: "relay" });
    run({ kind: "open-shortcuts" });
    expect(shell.joinVoice).toHaveBeenCalledWith("space-a", "lounge");
    expect(shell.leaveVoice).toHaveBeenCalledOnce();
    expect(shell.toggleMute).toHaveBeenCalledOnce();
    expect(shell.switchExperience).toHaveBeenCalledWith("relay");
    expect(shell.openShortcuts).toHaveBeenCalledOnce();
  });

  it("opens a Space by plain navigation without the shell", () => {
    const navigate = vi.fn();
    executeCommandIntent({ kind: "open-space", spaceId: "space/a" }, "account-a", navigate, vi.fn(), vi.fn());
    expect(navigate).toHaveBeenCalledWith("/spaces/space%2Fa", { state: { accountId: "account-a" } });
  });
});
