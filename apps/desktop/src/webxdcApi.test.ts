import { describe, expect, it } from "vitest";
import source from "../src-tauri/src/webxdc/webxdc.js?raw";

type Delivered = { serial: number };

type Page = {
  webxdc: {
    setUpdateListener: (
      callback: (update: Delivered) => void,
      serial?: number,
    ) => Promise<void>;
  };
  __webxdcReceiveUpdate: (update: Delivered) => void;
};

function load(initialUpdates: Delivered[] = []): Page {
  const window = {
    __WEBXDC_INITIAL__: {
      selfAddr: "a".repeat(64),
      selfName: "me",
      context: "dm",
      canWrite: true,
      local: {},
      updates: initialUpdates,
      storageQuotaBytes: 5 * 1024 * 1024,
    },
    ipc: { postMessage: () => {} },
  };
  // The host serves this exact file to the app view; the page scope is the
  // only global the script expects.
  new Function("window", source)(window);
  return window as unknown as Page;
}

const settle = () => new Promise((resolve) => setTimeout(resolve, 10));

describe("webxdc update delivery", () => {
  it("buffers an update that arrives before setUpdateListener and delivers it after the initial snapshot", async () => {
    const page = load([{ serial: 1 }]);
    page.__webxdcReceiveUpdate({ serial: 2 });

    const seen: Delivered[] = [];
    await page.webxdc.setUpdateListener((update) => seen.push(update));
    await settle();

    expect(seen.map((update) => update.serial)).toEqual([1, 2]);
  });

  it("keeps a live update that arrives during the initial snapshot flush after it", async () => {
    const page = load([{ serial: 1 }]);
    const seen: Delivered[] = [];
    await page.webxdc.setUpdateListener((update) => seen.push(update));
    page.__webxdcReceiveUpdate({ serial: 2 });
    await settle();

    expect(seen.map((update) => update.serial)).toEqual([1, 2]);
  });

  it("replays every stored update to a listener that passes no serial", async () => {
    const page = load([{ serial: 3 }, { serial: 1 }, { serial: 2 }]);
    const seen: Delivered[] = [];
    await page.webxdc.setUpdateListener((update) => seen.push(update));
    await settle();

    expect(seen.map((update) => update.serial)).toEqual([1, 2, 3]);
  });

  it("hands an app that passes its saved serial only the newer updates", async () => {
    const page = load([{ serial: 1 }, { serial: 2 }, { serial: 3 }]);
    const seen: Delivered[] = [];
    await page.webxdc.setUpdateListener((update) => seen.push(update), 2);
    page.__webxdcReceiveUpdate({ serial: 4 });
    await settle();

    expect(seen.map((update) => update.serial)).toEqual([3, 4]);
  });

  it("delivers a live update the snapshot already holds once", async () => {
    const page = load([{ serial: 1 }, { serial: 2 }]);
    const seen: Delivered[] = [];
    await page.webxdc.setUpdateListener((update) => seen.push(update));
    await settle();
    page.__webxdcReceiveUpdate({ serial: 2 });
    page.__webxdcReceiveUpdate({ serial: 3 });
    page.__webxdcReceiveUpdate({ serial: 3 });

    expect(seen.map((update) => update.serial)).toEqual([1, 2, 3]);
  });

  it("replays from the log, live updates included, when the listener is set again", async () => {
    const page = load([{ serial: 1 }]);
    await page.webxdc.setUpdateListener(() => {});
    await settle();
    page.__webxdcReceiveUpdate({ serial: 2 });
    const seen: Delivered[] = [];
    await page.webxdc.setUpdateListener((update) => seen.push(update), 0);
    await settle();

    expect(seen.map((update) => update.serial)).toEqual([1, 2]);
  });
});
