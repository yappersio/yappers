import { describe, expect, it, vi } from "vitest";

import { toggleActiveCallFlag, type CallFlagTargets } from "./callShortcuts";

function targets(overrides: Partial<CallFlagTargets> = {}) {
  const value: CallFlagTargets = {
    voiceChannelJoined: () => false,
    toggleVoiceFlag: vi.fn(),
    dmCallHasMedia: () => false,
    toggleDmCallFlag: vi.fn(),
    ...overrides,
  };
  return value;
}

describe("toggleActiveCallFlag", () => {
  it("mutes and deafens the voice channel the device has joined", () => {
    const value = targets({ voiceChannelJoined: () => true });
    expect(toggleActiveCallFlag("mute", value)).toBe(true);
    expect(toggleActiveCallFlag("deafen", value)).toBe(true);
    expect(value.toggleVoiceFlag).toHaveBeenNthCalledWith(1, "mute");
    expect(value.toggleVoiceFlag).toHaveBeenNthCalledWith(2, "deafen");
    expect(value.toggleDmCallFlag).not.toHaveBeenCalled();
  });

  it("mutes and deafens a DM call that has media", () => {
    const value = targets({ dmCallHasMedia: () => true });
    expect(toggleActiveCallFlag("mute", value)).toBe(true);
    expect(toggleActiveCallFlag("deafen", value)).toBe(true);
    expect(value.toggleDmCallFlag).toHaveBeenNthCalledWith(1, "mute");
    expect(value.toggleDmCallFlag).toHaveBeenNthCalledWith(2, "deafen");
    expect(value.toggleVoiceFlag).not.toHaveBeenCalled();
  });

  it("does not take the key in no call, so it goes on", () => {
    const value = targets();
    expect(toggleActiveCallFlag("mute", value)).toBe(false);
    expect(value.toggleVoiceFlag).not.toHaveBeenCalled();
    expect(value.toggleDmCallFlag).not.toHaveBeenCalled();
  });
});
