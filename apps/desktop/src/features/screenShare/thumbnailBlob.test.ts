import { describe, expect, it } from "vitest";

import { stillListed, thumbnailBlob } from "./NativeSourceList";

// The Go Live picker's thumbnails arrive as PNG data URLs; the app's CSP img-src allows blob: only.
describe("a native source thumbnail", () => {
  it("becomes PNG bytes for a blob URL", async () => {
    const bytes = [0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a];
    const blob = thumbnailBlob(`data:image/png;base64,${btoa(String.fromCharCode(...bytes))}`);
    expect(blob?.type).toBe("image/png");
    expect([...new Uint8Array(await blob!.arrayBuffer())]).toEqual(bytes);
  });

  it("is nothing for text that is not base64", () => {
    expect(thumbnailBlob("data:image/png;base64,***")).toBeNull();
    expect(thumbnailBlob("no comma")).toBeNull();
  });
});

it("lets a restored window be picked on the next refresh", () => {
  const source = { surface: "window" as const, id: "w:1", title: "Window", number: null,
    width: 640, height: 480, minimized: true, thumbnail: null };
  expect(stillListed([source], source.id)).toBeNull();
  expect(stillListed([{ ...source, minimized: false }], source.id)).toBe(source.id);
});
