import { describe, expect, it } from "vitest";

import { thumbnailBlob } from "./NativeSourceList";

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
