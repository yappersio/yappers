import { describe, expect, it, vi } from "vitest";

import { enCatalog } from "../../i18n/catalogs/en";

import {
  watchInChannel,
  type ChannelWatchDependencies,
  type ChannelWatchTarget,
} from "./scopedScreenShareActions";

const SPACE = "1".repeat(64);
const LOUNGE = "2".repeat(64);
const STAGE = "3".repeat(64);
const AIKO = { accountId: "account-aiko", deviceId: "device-aiko" };
const TARGET: ChannelWatchTarget = { spaceId: SPACE, channelId: LOUNGE, sharer: AIKO };

function setup(
  options: {
    inChannel?: string | null;
    /** What the join does to the voice state: lands in the channel, or nothing. */
    joinLands?: boolean;
    live?: boolean;
    watchOk?: boolean;
    beforeAsking?: () => void;
  } = {},
) {
  let channel = options.inChannel === undefined ? null : options.inChannel;
  const order: string[] = [];
  const notices: { tone: string; title: string }[] = [];
  const dependencies: ChannelWatchDependencies = {
    inChannel: (_space, channelId) => channel === channelId,
    async join(_space, channelId) {
      order.push("join");
      if (options.joinLands !== false) channel = channelId;
    },
    async isLive() {
      order.push("read");
      options.beforeAsking?.();
      return options.live ?? true;
    },
    async watch() {
      order.push("watch");
      return options.watchOk ?? true;
    },
    text: () => enCatalog.screenShare,
    notify: (notice) => notices.push(notice),
  };
  return {
    dependencies,
    order,
    notices,
    moveTo(next: string | null) {
      channel = next;
    },
  };
}

describe("one-click Watch in a voice channel", () => {
  it("watches at once where the device is in the channel already", async () => {
    const { dependencies, order } = setup({ inChannel: LOUNGE });
    expect(await watchInChannel(TARGET, undefined, dependencies)).toBe("watching");
    expect(order).toEqual(["read", "watch"]);
  });

  it("joins the channel first when the device is not in it, then opens the stage and watches", async () => {
    const { dependencies, order } = setup({ inChannel: null });
    const opened = vi.fn(() => order.push("stage"));
    expect(await watchInChannel(TARGET, opened, dependencies)).toBe("watching");
    expect(order).toEqual(["join", "stage", "read", "watch"]);
  });

  it("moves from another channel through the same join", async () => {
    const { dependencies, order } = setup({ inChannel: STAGE });
    expect(await watchInChannel(TARGET, undefined, dependencies)).toBe("watching");
    expect(order[0]).toBe("join");
  });

  it("does nothing more when the join did not happen: declined, refused or failed", async () => {
    const { dependencies, order } = setup({ inChannel: STAGE, joinLands: false });
    const opened = vi.fn();
    expect(await watchInChannel(TARGET, opened, dependencies)).toBe("cancelled");
    expect(order).toEqual(["join"]);
    expect(opened).not.toHaveBeenCalled();
  });

  it("tells a stream that ended while the device joined, and does not ask for it", async () => {
    const { dependencies, order, notices } = setup({ inChannel: null, live: false });
    expect(await watchInChannel(TARGET, undefined, dependencies)).toBe("ended");
    expect(order).toEqual(["join", "read"]);
    expect(notices).toEqual([
      { tone: "info", title: enCatalog.screenShare.streamEndedBeforeWatch },
    ]);
  });

  it("does not watch for a channel the device left while the streamers were read", async () => {
    let moveAway = () => {};
    const { dependencies, order, moveTo } = setup({
      inChannel: LOUNGE,
      beforeAsking: () => moveAway(),
    });
    moveAway = () => moveTo(STAGE);
    expect(await watchInChannel(TARGET, undefined, dependencies)).toBe("cancelled");
    expect(order).toEqual(["read"]);
  });

  it("says the watch failed when the sharer refuses it", async () => {
    const { dependencies } = setup({ inChannel: LOUNGE, watchOk: false });
    expect(await watchInChannel(TARGET, undefined, dependencies)).toBe("failed");
  });

  it("ignores a second click while the first is joining", async () => {
    let releaseJoin = () => {};
    const { dependencies, order } = setup({ inChannel: null });
    const join = dependencies.join;
    dependencies.join = async (spaceId, channelId) => {
      await new Promise<void>((resolve) => (releaseJoin = resolve));
      await join(spaceId, channelId);
    };
    const first = watchInChannel(TARGET, undefined, dependencies);
    await Promise.resolve();
    expect(await watchInChannel(TARGET, undefined, dependencies)).toBe("ignored");
    releaseJoin();
    expect(await first).toBe("watching");
    expect(order.filter((step) => step === "watch")).toHaveLength(1);
    // The flow is free again.
    expect(await watchInChannel(TARGET, undefined, dependencies)).toBe("watching");
  });

  it("is free again after a flow that threw", async () => {
    const { dependencies } = setup({ inChannel: LOUNGE });
    const failing: ChannelWatchDependencies = {
      ...dependencies,
      isLive: async () => {
        throw new Error("broken");
      },
    };
    await expect(watchInChannel(TARGET, undefined, failing)).rejects.toThrow("broken");
    expect(await watchInChannel(TARGET, undefined, dependencies)).toBe("watching");
  });
});
