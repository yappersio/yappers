import { describe, expect, it } from "vitest";
import source from "../src-tauri/src/webxdc/webxdc.js?raw";

type Delivered = { serial: number };

type Page = {
  webxdc: {
    setUpdateListener: (
      callback: (update: Delivered) => void,
      serialize?: boolean,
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
});
