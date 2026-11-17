import { beforeEach, describe, expect, it, vi } from "vitest";

import type { ScreenShareState, StreamPeer } from "../../bridge/screenShareBridge";

const bridge = vi.hoisted(() => ({
  getScreenShareState: vi.fn(),
  getScreenShareStreamers: vi.fn(),
}));

vi.mock("../../bridge/screenShareBridge", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../../bridge/screenShareBridge")>()),
  ...bridge,
}));

import { streamers } from "./streamersStore";
import { isPeerLive } from "./watchController";

const AIKO: StreamPeer = { accountId: "account-aiko", deviceId: "device-aiko" };
const KENJI: StreamPeer = { accountId: "account-kenji", deviceId: "device-kenji" };

function state(streams: StreamPeer[]): ScreenShareState {
  return {
    live: [],
    watching: [],
    streams: streams.map((sharer) => ({
      sharer, track: "screen",
      info: { generation: "5", sound: false,
        encodings: [{ id: 0, codec: "vp8", width: 1_280, height: 720, fps: 30,
          bitrateKbps: 2500, temporalLayers: 0 }] },
    })),
  };
}

beforeEach(() => {
  streamers.reset();
  bridge.getScreenShareState.mockReset();
  bridge.getScreenShareStreamers.mockReset();
});

describe("whether a sharer is still live", () => {
  it("is live when the call's announced streams name the sharer", async () => {
    bridge.getScreenShareState.mockResolvedValue(state([AIKO]));
    await expect(isPeerLive(AIKO)).resolves.toBe(true);
    expect(bridge.getScreenShareStreamers).not.toHaveBeenCalled();
  });

  it("is live when the presence of the channel the sharer was live in still names them", async () => {
    bridge.getScreenShareStreamers.mockResolvedValueOnce([AIKO]);
    await streamers.fetch("space", "lounge");
    bridge.getScreenShareState.mockResolvedValue(state([]));
    bridge.getScreenShareStreamers.mockResolvedValueOnce([KENJI, AIKO]);
    await expect(isPeerLive(AIKO)).resolves.toBe(true);
    expect(bridge.getScreenShareStreamers).toHaveBeenLastCalledWith("space", "lounge");
  });

  it("is not live when the channel's presence no longer names the sharer", async () => {
    bridge.getScreenShareStreamers.mockResolvedValueOnce([AIKO]);
    await streamers.fetch("space", "lounge");
    bridge.getScreenShareState.mockResolvedValue(state([]));
    bridge.getScreenShareStreamers.mockResolvedValueOnce([KENJI]);
    await expect(isPeerLive(AIKO)).resolves.toBe(false);
  });

  it("is not live where nothing says so, and a failing read is no", async () => {
    bridge.getScreenShareState.mockRejectedValue({ code: "app_locked" });
    await expect(isPeerLive(AIKO)).resolves.toBe(false);
    bridge.getScreenShareStreamers.mockResolvedValueOnce([AIKO]);
    await streamers.fetch("space", "lounge");
    bridge.getScreenShareStreamers.mockRejectedValueOnce({ code: "scoped_network_unavailable" });
    await expect(isPeerLive(AIKO)).resolves.toBe(false);
  });
});
