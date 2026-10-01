import { afterEach, describe, expect, it, vi } from "vitest";
import { gifImage, MANUAL_STATIC_IMAGE_MAX_AXIS, prepareImageUrl } from "./imagePreview";

afterEach(() => { vi.unstubAllGlobals(); vi.restoreAllMocks(); });
const bytes = new ArrayBuffer(16);
function raster(width = 64, height = 48) {
  const bitmap = { width, height, close: vi.fn() };
  const canvas = {
    width: 0, height: 0,
    getContext: vi.fn(() => ({ drawImage: vi.fn() })),
    toBlob: vi.fn((callback: (blob: Blob | null) => void) => {
      callback(new Blob(["png"], { type: "image/png" }));
    }),
  };
  vi.stubGlobal("createImageBitmap", vi.fn(async () => bitmap));
  vi.stubGlobal("document", { createElement: vi.fn(() => canvas) });
  return { bitmap, canvas };
}

describe("static image ownership", () => {
  it("recognizes parameterized GIF MIME but does not make audio/PNG/WebP motion-dependent", () => {
    expect(gifImage({ fileName: "file", mediaType: "image/gif; charset=binary" })).toBe(true);
    expect(gifImage({ fileName: "photo.gif", mediaType: "application/octet-stream" })).toBe(true);
    for (const mediaType of ["audio/ogg", "image/png", "image/webp"]) {
      expect(gifImage({ fileName: "photo.gif", mediaType })).toBe(false);
    }
  });
  it("creates animated GIF only in full motion; static mode creates PNG after rasterization", async () => {
    const { bitmap } = raster();
    const create = vi.spyOn(URL, "createObjectURL").mockReturnValue("blob:owned");
    const full = await prepareImageUrl(bytes, "image/gif", {
      still: false, maxAxis: 1024, live: () => true,
    });
    expect(full).toBe("blob:owned");
    expect(create.mock.calls[0]?.[0]).toHaveProperty("type", "image/gif");
    expect(createImageBitmap).not.toHaveBeenCalled();
    await prepareImageUrl(bytes, "image/gif", { still: true, maxAxis: 256, live: () => true });
    expect(create.mock.calls[1]?.[0]).toHaveProperty("type", "image/png");
    expect(bitmap.close).toHaveBeenCalledOnce();
  });
  it("closes a late bitmap without allocating canvas or creating URL", async () => {
    const { bitmap } = raster();
    let live = true;
    vi.stubGlobal("createImageBitmap", vi.fn(async () => { live = false; return bitmap; }));
    const create = vi.spyOn(URL, "createObjectURL");
    expect(await prepareImageUrl(bytes, "image/gif", {
      still: true, maxAxis: 256, live: () => live,
    })).toBeNull();
    expect(document.createElement).not.toHaveBeenCalled();
    expect(create).not.toHaveBeenCalled();
    expect(bitmap.close).toHaveBeenCalledOnce();
  });
  it("drops late encoded PNG, closes bitmap and clears canvas backing storage", async () => {
    const { bitmap, canvas } = raster();
    let live = true;
    canvas.toBlob.mockImplementation((callback) => {
      live = false; callback(new Blob(["png"], { type: "image/png" }));
    });
    const create = vi.spyOn(URL, "createObjectURL");
    expect(await prepareImageUrl(bytes, "image/gif", {
      still: true, maxAxis: 256, live: () => live,
    })).toBeNull();
    expect(create).not.toHaveBeenCalled();
    expect(bitmap.close).toHaveBeenCalledOnce();
    expect([canvas.width, canvas.height]).toEqual([0, 0]);
  });
  it("bounds the manual raster to 4096 long axis / 16MP and preserves aspect", async () => {
    const { bitmap, canvas } = raster(8192, 4096);
    let encodedSize: number[] = [];
    canvas.toBlob.mockImplementation((callback) => {
      encodedSize = [canvas.width, canvas.height]; callback(null);
    });
    expect(await prepareImageUrl(bytes, "image/gif", {
      still: true, maxAxis: MANUAL_STATIC_IMAGE_MAX_AXIS, live: () => true,
    })).toBeNull();
    expect(encodedSize).toEqual([4096, 2048]);
    expect(bitmap.close).toHaveBeenCalledOnce();
  });
  it("falls back without animated URL when canvas/codec cannot produce a static frame", async () => {
    const { bitmap, canvas } = raster();
    canvas.getContext.mockReturnValue(null as never);
    const create = vi.spyOn(URL, "createObjectURL");
    expect(await prepareImageUrl(bytes, "image/gif", {
      still: true, maxAxis: 256, live: () => true,
    })).toBeNull();
    expect(create).not.toHaveBeenCalled();
    expect(bitmap.close).toHaveBeenCalledOnce();
  });
});
