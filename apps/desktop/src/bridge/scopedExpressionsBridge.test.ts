import { invoke } from "@tauri-apps/api/core";
import { beforeEach, describe, expect, it, vi } from "vitest";

import {
  expressionsStoreSticker,
  scopedExpressionsList,
  scopedGiphyRating,
  scopedSendSticker,
} from "./scopedExpressionsBridge";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));

const SPACE_ID = "1".repeat(64);
const CHANNEL_ID = "2".repeat(64);
const MESSAGE_ID = "3".repeat(64);
const OPERATION_ID = "4".repeat(64);
const ORIGIN_ID = "5".repeat(64);
const STICKER_ID = "6".repeat(64);

describe("scoped expressions bridge", () => {
  beforeEach(() => vi.mocked(invoke).mockReset());

  it("parses the Space pack's list", async () => {
    vi.mocked(invoke).mockResolvedValue({
      enabled: true,
      maxItems: 120,
      items: [
        {
          messageId: MESSAGE_ID,
          createOperationId: OPERATION_ID,
          originOperationId: ORIGIN_ID,
          title: "Smiley",
          width: 96,
          height: 96,
          stickerId: STICKER_ID,
          createdAtMs: 1,
        },
      ],
    });
    const pack = await scopedExpressionsList(SPACE_ID);
    expect(pack.enabled).toBe(true);
    expect(pack.items[0]?.title).toBe("Smiley");
    expect(invoke).toHaveBeenCalledWith("scoped_expressions_list", { spaceId: SPACE_ID });
  });

  it("sends a personal sticker as its own message", async () => {
    vi.mocked(invoke).mockResolvedValue({ messageId: MESSAGE_ID, operationId: OPERATION_ID });
    await scopedSendSticker(
      SPACE_ID,
      CHANNEL_ID,
      { kind: "personal", stickerId: STICKER_ID, title: "Smiley" },
      null,
    );
    expect(invoke).toHaveBeenCalledWith("scoped_send_sticker", {
      spaceId: SPACE_ID,
      channelId: CHANNEL_ID,
      sticker: { kind: "personal", stickerId: STICKER_ID, title: "Smiley" },
      replyTo: null,
    });
  });

  it("accepts only the three rating codes", async () => {
    vi.mocked(invoke).mockResolvedValue({ rating: "pg-13" });
    await expect(scopedGiphyRating(SPACE_ID)).resolves.toBe("pg-13");
    vi.mocked(invoke).mockResolvedValue({ rating: "nc-17" });
    await expect(scopedGiphyRating(SPACE_ID)).rejects.toThrow();
  });

  it("parses preview and confirmed sticker saves with their created and pending flags", async () => {
    const sticker = {
      stickerId: STICKER_ID,
      title: "",
      width: 160,
      height: 160,
      encodedBytes: 4,
    };
    vi.mocked(invoke)
      .mockResolvedValueOnce({ ...sticker, created: true, pending: true })
      .mockResolvedValueOnce({ ...sticker, created: false, pending: false });
    await expect(expressionsStoreSticker(new Uint8Array([1, 2, 3, 4]), { preview: true }))
      .resolves.toEqual({ ...sticker, created: true, pending: true });
    await expect(expressionsStoreSticker(new Uint8Array([1, 2, 3, 4])))
      .resolves.toEqual({ ...sticker, created: false, pending: false });
    const bodies = vi.mocked(invoke).mock.calls.map((call) => call[1]) as Uint8Array[];
    expect(vi.mocked(invoke).mock.calls.map((call) => call[0]))
      .toEqual(["expressions_store_sticker", "expressions_store_sticker"]);
    const meta = bodies.map((body) => {
      const length = new DataView(body.buffer, body.byteOffset, body.byteLength).getUint32(0, false);
      return JSON.parse(new TextDecoder().decode(body.subarray(4, 4 + length))) as { preview: boolean };
    });
    expect(meta).toEqual([{ preview: true }, { preview: false }]);

    vi.mocked(invoke).mockResolvedValueOnce({ ...sticker, created: true });
    await expect(expressionsStoreSticker(new Uint8Array([1]))).rejects.toThrow();
  });
});
