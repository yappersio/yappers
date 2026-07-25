import { describe, expect, it, vi } from "vitest";

import {
  consumeNativeUrls,
  startNativeOpenIntentIntake,
  type NativeDeepLinkSource,
  type NativeOpenIntentSink,
} from "./nativeOpenIntents";

const accountId = "a".repeat(64);

describe("native open-intent intake", () => {
  it("registers running listener before reading cold URLs", async () => {
    const order: string[] = [];
    let runningHandler: ((urls: string[]) => void) | null = null;
    const unlisten = vi.fn();
    const source: NativeDeepLinkSource = {
      async onOpenUrl(handler) {
        order.push("listen");
        runningHandler = handler;
        return unlisten;
      },
      async getCurrent() {
        order.push("current");
        return [`iroh-hub://messages/${accountId}`];
      },
    };
    const sink = sinkFixture();
    const cleanup = await startNativeOpenIntentIntake(source, sink);
    expect(order).toEqual(["listen", "current"]);
    expect(sink.accept).toHaveBeenCalledWith({
      kind: "open-message",
      accountId,
    });

    runningHandler!([`iroh-hub://people/${accountId}`]);
    expect(sink.accept).toHaveBeenLastCalledWith({
      kind: "open-person",
      accountId,
    });
    cleanup();
    expect(unlisten).toHaveBeenCalledOnce();
  });

  it("bounds each activation and rejects invalid entries without forwarding raw URLs", () => {
    const sink = sinkFixture();
    consumeNativeUrls(
      [
        "iroh-hub://devices",
        "iroh-hub://messages/%ZZ",
        7,
        ...Array.from({ length: 8 }, () => "iroh-hub://activity"),
      ],
      sink,
    );
    expect(sink.reject).toHaveBeenCalledWith("queue-overflow");
    expect(sink.reject).toHaveBeenCalledWith("invalid-encoding");
    expect(sink.reject).toHaveBeenCalledWith("invalid-url");
    expect(JSON.stringify(sink.accept.mock.calls)).not.toContain("%ZZ");
  });

  it("cleans the running listener if cold intake fails", async () => {
    const unlisten = vi.fn();
    const source: NativeDeepLinkSource = {
      async onOpenUrl() {
        return unlisten;
      },
      async getCurrent() {
        throw new Error("unavailable");
      },
    };
    await expect(
      startNativeOpenIntentIntake(source, sinkFixture()),
    ).rejects.toThrow("unavailable");
    expect(unlisten).toHaveBeenCalledOnce();
  });
});

function sinkFixture() {
  return {
    accept: vi.fn<NativeOpenIntentSink["accept"]>(),
    reject: vi.fn<NativeOpenIntentSink["reject"]>(),
  };
}
