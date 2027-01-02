import { beforeEach, describe, expect, it, vi } from "vitest";

import {
  webxdcChannelInstance,
  webxdcSendChannelInstance,
  type WebxdcChannelInstance,
} from "../../bridge/webxdcBridge";
import { rememberCatalogSource } from "./catalogSources";
import { sendAppWithCatalog } from "./WebxdcAddDialog";
import { refreshChannelApp, webxdcStore } from "./webxdcStore";

vi.mock("../../bridge/webxdcBridge", async (original) => ({
  ...(await original<typeof import("../../bridge/webxdcBridge")>()),
  webxdcChannelInstance: vi.fn(),
  webxdcSendChannelInstance: vi.fn(),
}));
vi.mock("./catalogSources", async (original) => ({
  ...(await original<typeof import("./catalogSources")>()),
  rememberCatalogSource: vi.fn(),
}));

const ACCOUNT = "a".repeat(64);
const PEER = "b".repeat(64);
const ROOM = "c".repeat(64);
const CHANNEL = "d".repeat(64);
const OPERATION = "e".repeat(64);
const SOURCE = { appId: "checklist", version: "1.2.0", sha256: "f".repeat(64), keyFingerprint: "b3c9", bundleHash: "e".repeat(64) };

function channelInstance(instance: string, summary: string): WebxdcChannelInstance {
  return {
    instance,
    roomId: ROOM,
    channelId: CHANNEL,
    operationId: OPERATION,
    createdBy: ACCOUNT,
    context: "group",
    manifestName: "Checklist",
    iconHash: null,
    bundleHash: "e".repeat(64),
    bundleOriginId: "5".repeat(64),
    bundleFileName: "checklist.xdc",
    bundleBytes: 100,
    lastSerial: 3,
    lastSeenSerial: 3,
    summary,
    needsNewer: false,
  };
}

function deferred<T>() {
  let resolve!: (value: T) => void;
  const promise = new Promise<T>((done) => { resolve = done; });
  return { promise, resolve };
}

async function flush(times = 8) {
  for (let index = 0; index < times; index += 1) await Promise.resolve();
}

describe("sending a channel catalog Yapp when its timeline card reads too (#70)", () => {
  beforeEach(() => {
    webxdcStore.setState(webxdcStore.getInitialState(), true);
    webxdcStore.setState({ accountId: ACCOUNT, channelApps: new Map() });
    vi.mocked(rememberCatalogSource).mockReset();
    vi.mocked(webxdcSendChannelInstance).mockReset().mockResolvedValue(OPERATION);
    vi.mocked(webxdcChannelInstance).mockReset();
  });

  it.each([["timeline first", true], ["send first", false]] as const)(
    "remembers the catalog source with completion order %s (#70)",
    async (_label, timelineResolvesFirst) => {
      const sendRead = deferred<WebxdcChannelInstance>();
      const timelineRead = deferred<WebxdcChannelInstance>();
      const sentRow = channelInstance("1".repeat(32), "3 of 5 done");
      const newerRow = channelInstance("2".repeat(32), "5 of 5 done");
      vi.mocked(webxdcChannelInstance)
        .mockReturnValueOnce(sendRead.promise)
        .mockReturnValueOnce(timelineRead.promise);

      const sending = sendAppWithCatalog(
        { kind: "channel", roomId: ROOM, channelId: CHANNEL, name: "Channel" },
        "checklist.xdc",
        new Uint8Array([1]),
        { resetState: false },
        null,
        SOURCE,
      );
      await flush();
      expect(webxdcChannelInstance).toHaveBeenCalledTimes(1);
      const timeline = refreshChannelApp(ROOM, CHANNEL, OPERATION);
      expect(webxdcChannelInstance).toHaveBeenCalledTimes(2);

      if (timelineResolvesFirst) {
        timelineRead.resolve(newerRow);
        await expect(timeline).resolves.toEqual(newerRow);
        expect(webxdcStore.getState().channelApps.get(OPERATION)?.summary).toBe("5 of 5 done");
        // The send's older read is superseded: it returns the newer cached row, not undefined.
        sendRead.resolve(sentRow);
        await expect(sending).resolves.toBe(newerRow.instance);
        expect(rememberCatalogSource).toHaveBeenCalledWith(newerRow.instance, SOURCE);
        expect(webxdcStore.getState().channelApps.get(OPERATION)?.summary).toBe("5 of 5 done");
      } else {
        sendRead.resolve(sentRow);
        await expect(sending).resolves.toBe(sentRow.instance);
        expect(rememberCatalogSource).toHaveBeenCalledWith(sentRow.instance, SOURCE);
        expect(webxdcStore.getState().channelApps.get(OPERATION)?.summary).toBe("3 of 5 done");
        timelineRead.resolve(newerRow);
        await expect(timeline).resolves.toEqual(newerRow);
        expect(webxdcStore.getState().channelApps.get(OPERATION)?.summary).toBe("5 of 5 done");
      }
    },
  );
});
