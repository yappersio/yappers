import { afterEach, describe, expect, it, vi } from "vitest";
import type { PortalRequest } from "../../../ui/portal/types";
import { createArtworkBitmapCache } from "../../../ui/art/artworkBitmapCache";
import { captionLayer } from "./spacePortal";
const deps = vi.hoisted(() => ({ acquire: vi.fn(), mini: vi.fn() }));
vi.mock("../decor/aperture", () => ({ acquireApertureBitmap: deps.acquire }));
vi.mock("./layers", async (importOriginal) => {
  const actual = await importOriginal<typeof import("./layers")>();
  return { ...actual, miniLens: deps.mini, portalLayer: (doc: Document) => doc.createElement("div"),
    nameSpan: (doc: Document, name: string) => { const element = doc.createElement("span"); element.textContent = name; return element; },
    arrowGlyph: (doc: Document) => doc.createElement("span") };
});
function node() {
  const attrs = new Map<string, string>();
  const element = { dataset: {} as Record<string,string>, children: [] as unknown[], textContent: "",
    append(...children: unknown[]) { element.children.push(...children); },
    getAttribute(name: string) { return name.startsWith("data-") ? element.dataset[name.slice(5)] ?? null : attrs.get(name) ?? null; },
    setAttribute(name: string, value: string) { attrs.set(name, value); },
  };
  return element;
}
const doc = () => ({ documentElement: { lang: "en" }, createElement: node } as unknown as Document);
const request: PortalRequest = { kind: "space", arrivalKey: "p5-caption", navigate: () => undefined,
  from: { place: { kind: "catalog", id: "city-copenhagen" }, label: "From" },
  to: { place: { kind: "catalog", id: "city-copenhagen" }, label: "To", facts: {} } };
function bitmap() { return { width: 17, height: 17, close: vi.fn() } as unknown as ImageBitmap; }
function deferred<T>() { let resolve!: (value: T) => void; const promise = new Promise<T>((yes) => { resolve = yes; }); return { promise, resolve }; }
afterEach(() => vi.unstubAllGlobals());

describe("Lens caption clone ownership", () => {
  it("uses owned mini-lens clones and closes them after synchronous canvas copying", async () => {
    const original = bitmap(), first = bitmap(), second = bitmap();
    const cache = createArtworkBitmapCache({ maxEntries: 0, budgetBytes: 0 });
    deps.acquire.mockReset().mockImplementation(() => cache.acquire("same", async () => original));
    const clone = vi.fn().mockResolvedValueOnce(first).mockResolvedValueOnce(second);
    vi.stubGlobal("createImageBitmap", clone);
    deps.mini.mockReset().mockImplementation((_doc, owned: ImageBitmap) => {
      expect(owned).not.toBe(original); expect(owned.close).not.toHaveBeenCalled(); return node();
    });
    await captionLayer(doc(), request, 1);
    expect(clone).toHaveBeenCalledTimes(2); expect(clone).toHaveBeenCalledWith(original);
    expect(deps.mini).toHaveBeenCalledTimes(2);
    expect(first.close).toHaveBeenCalledTimes(1); expect(second.close).toHaveBeenCalledTimes(1);
    expect(original.close).toHaveBeenCalledTimes(1); expect(cache.bytes()).toBe(0);
  });
  it("holds the shared aperture until both async clone snapshots settle", async () => {
    const original = bitmap(), first = bitmap(), second = bitmap();
    const cache = createArtworkBitmapCache({ maxEntries: 0, budgetBytes: 0 });
    deps.acquire.mockReset().mockImplementation(() => cache.acquire("same", async () => original));
    const a = deferred<ImageBitmap>(), b = deferred<ImageBitmap>(), entered = deferred<void>();
    vi.stubGlobal("createImageBitmap", vi.fn().mockImplementationOnce(() => a.promise)
      .mockImplementationOnce(() => { entered.resolve(); return b.promise; }));
    const copied = deferred<void>();
    deps.mini.mockReset().mockImplementation(() => { copied.resolve(); return node(); });
    const work = captionLayer(doc(), request, 1);
    await entered.promise; cache.clear(); a.resolve(first); await copied.promise;
    expect(original.close).not.toHaveBeenCalled(); expect(first.close).toHaveBeenCalledTimes(1);
    b.resolve(second); await work;
    expect(original.close).toHaveBeenCalledTimes(1); expect(second.close).toHaveBeenCalledTimes(1);
  });
  it("keeps empty-lens fallback on clone failure and closes owned clones if drawing throws", async () => {
    const original = bitmap(), owned = bitmap();
    const cache = createArtworkBitmapCache({ maxEntries: 0, budgetBytes: 0 });
    deps.acquire.mockReset().mockImplementation(() => cache.acquire("same", async () => original));
    vi.stubGlobal("createImageBitmap", vi.fn().mockRejectedValueOnce(new Error("clone failed")).mockResolvedValueOnce(owned));
    deps.mini.mockReset().mockImplementation((_doc, image: ImageBitmap | null) => {
      if (image !== null) throw new Error("draw failed"); return node();
    });
    await expect(captionLayer(doc(), request, 1)).rejects.toThrow("draw failed");
    expect(deps.mini).toHaveBeenCalledWith(expect.anything(), null);
    expect(owned.close).toHaveBeenCalledTimes(1); expect(original.close).toHaveBeenCalledTimes(1);
    expect(cache.bytes()).toBe(0);
  });
});
