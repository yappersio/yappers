import { describe, expect, it } from "vitest";

import { parsePersonalStickerDocument } from "./personalStickerStore";

const ID = "a".repeat(64);

describe("personal sticker document", () => {
  it("starts empty for a missing or unreadable document", () => {
    expect(parsePersonalStickerDocument(null)).toEqual({ version: 1, stickers: [], favourites: [] });
    expect(parsePersonalStickerDocument("{not json")).toEqual({ version: 1, stickers: [], favourites: [] });
    expect(parsePersonalStickerDocument(JSON.stringify({ version: 2, stickers: [] }))).toEqual({
      version: 1,
      stickers: [],
      favourites: [],
    });
  });

  it("keeps valid entries and drops malformed ones", () => {
    const document = parsePersonalStickerDocument(
      JSON.stringify({
        version: 1,
        stickers: [
          { id: ID, title: "wave", width: 64, height: 64, encodedBytes: 120, createdAtMs: 1 },
          { id: "not-hex", title: "bad" },
        ],
        favourites: [ID, 7],
      }),
    );
    expect(document.stickers).toHaveLength(1);
    expect(document.stickers[0]?.id).toBe(ID);
    expect(document.favourites).toEqual([ID]);
  });
});

// Review M10: a sticker's broadcast name is the person's own, empty until
// they give one, and editable after the import.
describe("personal sticker names", () => {
  it("renames a sticker, keeps its spaces and keeps the name inside the title bound", async () => {
    const { usePersonalStickers } = await import("./personalStickerStore");
    const store = usePersonalStickers.getState();
    store.add({ id: ID, title: "", width: 64, height: 64, encodedBytes: 120 });
    usePersonalStickers.getState().rename(ID, "wave hello");
    expect(usePersonalStickers.getState().document.stickers[0]?.title).toBe("wave hello");
    usePersonalStickers.getState().rename(ID, "é".repeat(40));
    expect(new TextEncoder().encode(
      usePersonalStickers.getState().document.stickers[0]?.title ?? "",
    ).length).toBeLessThanOrEqual(64);
  });
});
