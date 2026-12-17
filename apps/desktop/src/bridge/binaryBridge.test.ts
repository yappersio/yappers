import { invoke } from "@tauri-apps/api/core";
import { afterEach, describe, expect, it, vi } from "vitest";

import { encodeBinaryEnvelope, invokeBinary } from "./binaryBridge";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));

afterEach(() => {
  vi.unstubAllGlobals();
  vi.mocked(invoke).mockReset();
});

describe("binary bridge requests", () => {
  it("encodes metadata and bytes as one raw envelope, never JSON numbers", async () => {
    vi.mocked(invoke).mockResolvedValue("ok");
    const bytes = Uint8Array.of(0, 255, 7);
    await expect(invokeBinary("demo_binary", { request: { fileName: "a.xdc" } }, bytes)).resolves.toBe("ok");
    expect(invoke).toHaveBeenCalledWith(
      "demo_binary",
      encodeBinaryEnvelope({ request: { fileName: "a.xdc" } }, bytes),
    );
  });

  it("falls back to one base64 data string on a mobile WebView without a raw body", async () => {
    vi.stubGlobal("navigator", { userAgent: "Android" });
    vi.mocked(invoke).mockResolvedValue("ok");
    await invokeBinary("demo_binary", { request: { fileName: "a.xdc" } }, Uint8Array.of(0, 255, 7));
    expect(invoke).toHaveBeenCalledWith("demo_binary", {
      request: { fileName: "a.xdc" },
      data: "AP8H",
    });
  });
});
