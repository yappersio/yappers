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

/** The page, and every bridge message it posted (parsed). */
function load(): { page: Page; posted: unknown[] } {
  const posted: unknown[] = [];
  const window = {
    __WEBXDC_INITIAL__: {
      selfAddr: "a".repeat(64),
      selfName: "me",
      context: "dm",
      canWrite: true,
      local: {},
      storageQuotaBytes: 5 * 1024 * 1024,
    },
    ipc: { postMessage: (text: string) => posted.push(JSON.parse(text)) },
  };
  // The host serves this exact file to the app view; the page scope is the
  // only global the script expects.
  new Function("window", source)(window);
  return { page: window as unknown as Page, posted };
}

const settle = () => new Promise((resolve) => setTimeout(resolve, 10));

/** What the host does for a replay request: deliver the stored tail in order. */
function deliver(page: Page, serials: number[]): void {
  for (const serial of serials) page.__webxdcReceiveUpdate({ serial });
}

describe("webxdc update delivery (snapshot plus tail)", () => {
  it("asks the host for every stored update when the listener passes no serial", async () => {
    const { page, posted } = load();
    const seen: Delivered[] = [];
    await page.webxdc.setUpdateListener((update) => seen.push(update));
    expect(posted).toEqual([{ type: "replay", after: 0 }]);
    deliver(page, [1, 2, 3]);
    await settle();

    expect(seen.map((update) => update.serial)).toEqual([1, 2, 3]);
  });

  it("asks only for the tail after the serial an app saved with its own snapshot", async () => {
    const { page, posted } = load();
    const seen: Delivered[] = [];
    await page.webxdc.setUpdateListener((update) => seen.push(update), 2);
    expect(posted).toEqual([{ type: "replay", after: 2 }]);
    deliver(page, [3, 4]);
    await settle();

    expect(seen.map((update) => update.serial)).toEqual([3, 4]);
  });

  it("keeps a delivery that arrives during the listener's flush after it", async () => {
    const { page } = load();
    const seen: Delivered[] = [];
    await page.webxdc.setUpdateListener((update) => seen.push(update));
    deliver(page, [1, 2]);
    await settle();

    expect(seen.map((update) => update.serial)).toEqual([1, 2]);
  });

  it("delivers an update it already received once", async () => {
    const { page } = load();
    const seen: Delivered[] = [];
    await page.webxdc.setUpdateListener((update) => seen.push(update));
    await settle();
    deliver(page, [1, 2, 2, 3, 3]);

    expect(seen.map((update) => update.serial)).toEqual([1, 2, 3]);
  });

  it("asks the host once and replays from what it received when the listener is set again", async () => {
    const { page, posted } = load();
    await page.webxdc.setUpdateListener(() => {});
    deliver(page, [1, 2]);
    await settle();
    const seen: Delivered[] = [];
    await page.webxdc.setUpdateListener((update) => seen.push(update), 0);
    await settle();

    expect(posted).toEqual([{ type: "replay", after: 0 }]);
    expect(seen.map((update) => update.serial)).toEqual([1, 2]);
  });
});
