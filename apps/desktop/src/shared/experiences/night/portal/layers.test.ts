import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const deps = vi.hoisted(() => ({
  target: { look: "night-dark" as const, width: 120, height: 80, dpr: 2 },
  paint: vi.fn(),
}));
vi.mock("../../../ui/portal/worldBakeQueue", async (importOriginal) => {
  const actual = await importOriginal<typeof import("../../../ui/portal/worldBakeQueue")>();
  return { ...actual, currentWorldTarget: () => deps.target };
});
vi.mock("../art/renderPlace", async (importOriginal) => {
  const actual = await importOriginal<typeof import("../art/renderPlace")>();
  return { ...actual, paintCatalogRegion: deps.paint };
});

import { textures } from "../../../ui/portal/textureCache";
import { createWorldHandle, retireCanceledSpare } from "../../../ui/portal/worldSlots";
import { buildPlace, claimPlaceView, clearPlace, paintDpr, placeTextureKey, placeViewGeneration, placeViewIn, requestPlace, requestWorldBlur, requestWorldGhost, showTexture, type PlaceRequest } from "./layers";

function bitmap(width = 180, height = 120) {
  return { width, height, close: vi.fn() } as unknown as ImageBitmap;
}
function canvas() {
  const transfer = vi.fn();
  const node = { width: 180, height: 120, getContext: () => ({ transferFromImageBitmap: transfer }) } as unknown as HTMLCanvasElement;
  return { node, transfer };
}
const request = (): PlaceRequest => ({ place: { kind: "catalog", id: "night-istanbul" }, kind: "world", w: 120, h: 80, dpr: 2, framing: { fx: 0.5, fy: 0.5, zoom: 1 }, lite: false });
async function drain() { for (let i = 0; i < 20; i += 1) await Promise.resolve(); }

/** Records the actual buildPlace/clearPlace DOM contract without mocking their view/pin ownership. */
class RecordedElement {
  readonly dataset: Record<string, string> = {};
  readonly style: Partial<CSSStyleDeclaration> = {};
  readonly attributes = new Map<string, string>();
  readonly children: RecordedElement[] = [];
  readonly transfer = vi.fn();
  parentNode: RecordedElement | null = null;
  width = 0;
  height = 0;
  constructor(readonly tagName: string, readonly ownerDocument: Document) {}
  setAttribute(name: string, value: string) {
    if (name.startsWith("data-")) this.dataset[this.dataKey(name)] = value;
    else this.attributes.set(name, value);
  }
  getAttribute(name: string) {
    return name.startsWith("data-") ? this.dataset[this.dataKey(name)] ?? null : this.attributes.get(name) ?? null;
  }
  removeAttribute(name: string) { this.attributes.delete(name); }
  private dataKey(name: string) { return name.slice(5).replace(/-([a-z])/g, (_match, letter: string) => letter.toUpperCase()); }
  append(...children: RecordedElement[]) {
    for (const child of children) { child.parentNode = this; this.children.push(child); }
  }
  replaceChildren(...children: RecordedElement[]) {
    for (const child of this.children) child.parentNode = null;
    this.children.length = 0;
    this.append(...children);
  }
  querySelectorAll() {
    const found: RecordedElement[] = [];
    const walk = (node: RecordedElement) => { for (const child of node.children) { if (child.tagName === "CANVAS") found.push(child); walk(child); } };
    walk(this);
    return found;
  }
  getAnimations() { return []; }
  getContext() { return {transferFromImageBitmap:this.transfer}; }
}

function recordedDocument() {
  const doc = {
    documentElement:{style:{zoom:""}},
    createElement(tag: string): RecordedElement { return new RecordedElement(tag.toUpperCase(), doc as unknown as Document); },
  };
  return doc;
}

beforeEach(() => {
  deps.target.width = 120;
  deps.target.dpr = 2;
  deps.paint.mockReset();
  textures.releaseExcept("sky-light");
});
afterEach(() => { vi.restoreAllMocks(); vi.unstubAllGlobals(); });

describe("Night world pixels", () => {
  it("redraws both glass copies on return without reviving a retired world", async () => {
    const doc = recordedDocument();
    vi.stubGlobal("document", doc);
    const slot = doc.createElement("div") as unknown as HTMLElement;
    const key = placeTextureKey(request());
    const glass = [`${key}|glass-soft`, `${key}|glass-deep`];
    for (const name of [key, ...glass]) textures.put(name, bitmap(), { worldGroup: key });
    const clone = vi.spyOn(textures, "cloneForRenderer").mockImplementation(async () => bitmap());
    const shown = buildPlace(slot, request(), { life: false });
    expect(await shown.ready).toBe(true);
    await drain();
    clone.mockClear();
    shown.restoreGlass();
    await drain();
    expect(clone.mock.calls.map(([key]) => key)).toEqual(glass);
    clearPlace(slot);
    shown.restoreGlass();
    expect(clone).toHaveBeenCalledTimes(2);
  });
  it.each([false, true])("A→pending local B→A retires B pins/backing unless newer same-key preparation claimed it (claimed: %s)", async (claimed) => {
    const doc = recordedDocument();
    vi.stubGlobal("document", doc);
    const front = doc.createElement("div");
    const back = doc.createElement("div");
    const aRequest = {...request(), place:{kind:"catalog", id:"night-london"} as const};
    const bRequest = {...request(), place:{kind:"catalog", id:"night-paris"} as const};
    const aKey = placeTextureKey(aRequest);
    const bKey = placeTextureKey(bRequest);
    const originalA = bitmap();
    const originalB = bitmap();
    textures.put(aKey, originalA, {worldGroup:aKey});
    textures.put(bKey, originalB, {worldGroup:bKey});
    let finish!: (value: ImageBitmap) => void;
    vi.spyOn(textures, "cloneForRenderer").mockResolvedValueOnce(bitmap())
      .mockImplementationOnce(() => new Promise((resolve) => { finish = resolve; }));
    const a = buildPlace(front as unknown as HTMLElement, aRequest, {glass:false, life:false});
    expect(await a.ready).toBe(true);
    const incoming = buildPlace(back as unknown as HTMLElement, bRequest, {glass:false, life:false});
    const generation = placeViewGeneration(incoming);
    const world = createWorldHandle([front as unknown as HTMLElement, back as unknown as HTMLElement], {
      clearSpare:(slot) => { const view = placeViewIn(slot); if (view !== null) clearPlace(slot, view); },
    });
    await drain();
    const bCanvas = back.querySelectorAll()[0];
    textures.release(bKey);
    expect(originalB.close).not.toHaveBeenCalled(); // actual view pin holds its cache-owned source
    if (claimed) claimPlaceView(incoming); // real portal reuse API; no new DOM/key needed
    expect(retireCanceledSpare(world, back as unknown as HTMLElement,
      () => placeViewIn(back as unknown as HTMLElement) === incoming && placeViewGeneration(incoming) === generation)).toBe(!claimed);
    const late = bitmap();
    finish(late);
    expect(await incoming.ready).toBe(claimed);
    if (claimed) {
      expect(placeViewIn(back as unknown as HTMLElement)).toBe(incoming);
      expect(bCanvas.transfer).toHaveBeenCalledExactlyOnceWith(late);
      expect(originalB.close).not.toHaveBeenCalled();
      clearPlace(back as unknown as HTMLElement, incoming);
    } else {
      expect(placeViewIn(back as unknown as HTMLElement)).toBeNull();
      expect(bCanvas.transfer).not.toHaveBeenCalled();
      expect(late.close).toHaveBeenCalledTimes(1);
    }
    expect([bCanvas.width, bCanvas.height]).toEqual([0, 0]);
    expect(originalB.close).toHaveBeenCalledTimes(1);
    expect(placeViewIn(front as unknown as HTMLElement)).toBe(a);
    const aCanvas = front.querySelectorAll()[0];
    expect([aCanvas.width, aCanvas.height]).toEqual([180, 120]);
    expect(originalA.close).not.toHaveBeenCalled();
    clearPlace(front as unknown as HTMLElement, a);
  });
  it("caps world keys but leaves a box's DPR policy unchanged", () => {
    const world = request();
    expect(paintDpr(world)).toBe(1.5);
    expect(placeTextureKey(world)).toBe(placeTextureKey({ ...world, dpr: 1.5 }));
    expect(placeTextureKey(world)).toMatch(/@1\.5$/);
    expect(paintDpr({ ...world, kind: "box" })).toBe(2);
    expect(placeTextureKey({ ...world, kind: "box" })).toMatch(/@2$/);
  });

  it("clearing a fresh container skips the empty animation query's style flush", () => {
    const getAnimations = vi.fn(() => []);
    const container = {
      childElementCount: 0,
      querySelectorAll: () => [],
      getAnimations,
      replaceChildren: vi.fn(),
    } as unknown as HTMLElement;
    clearPlace(container);
    expect(getAnimations).not.toHaveBeenCalled();
  });

  it("clearing the container invalidates pending paint before releasing its canvas backing", async () => {
    const { node, transfer } = canvas();
    let finish!: (value: ImageBitmap) => void;
    vi.spyOn(textures, "cloneForRenderer").mockImplementation(() => new Promise((resolve) => { finish = resolve; }));
    const animation = { cancel: vi.fn() };
    const container = { childElementCount: 1, querySelectorAll: () => [node], getAnimations: () => [animation], replaceChildren: vi.fn() } as unknown as HTMLElement;
    const pending = showTexture(node, "old");
    clearPlace(container);
    const stale = bitmap();
    finish(stale);
    expect(await pending).toBe(false);
    expect(transfer).not.toHaveBeenCalled();
    expect(stale.close).toHaveBeenCalledTimes(1);
    expect(animation.cancel).toHaveBeenCalledTimes(1);
    expect([node.width, node.height]).toEqual([0, 0]);
  });

  it("a newer clone wins and a stale view predicate never resurrects a cleared frame", async () => {
    const { node, transfer } = canvas();
    let finish!: (value: ImageBitmap) => void;
    const newer = bitmap(210, 140);
    const unused = bitmap();
    const clone = vi.spyOn(textures, "cloneForRenderer")
      .mockImplementationOnce(() => new Promise((resolve) => { finish = resolve; }))
      .mockResolvedValueOnce(newer)
      .mockResolvedValueOnce(unused);
    const old = showTexture(node, "old");
    expect(await showTexture(node, "new")).toBe(true);
    const stale = bitmap();
    finish(stale);
    expect(await old).toBe(false);
    expect(stale.close).toHaveBeenCalledTimes(1);
    expect(transfer).toHaveBeenCalledExactlyOnceWith(newer);
    expect([node.width, node.height]).toEqual([210, 140]);
    expect(await showTexture(node, "obsolete", () => false)).toBe(false);
    expect(unused.close).toHaveBeenCalledTimes(1);
    expect(clone).toHaveBeenCalledTimes(3);
    expect(transfer).toHaveBeenCalledTimes(1);
  });

  it("a renderer failure closes the untransferred clone once", async () => {
    const clone = bitmap();
    vi.spyOn(textures, "cloneForRenderer").mockResolvedValue(clone);
    const node = { width: 180, height: 120, getContext: () => { throw new Error("renderer failed"); } } as unknown as HTMLCanvasElement;
    await expect(showTexture(node, "A")).rejects.toThrow("renderer failed");
    expect(clone.close).toHaveBeenCalledTimes(1);
  });

  it("a stale queued world closes its bitmap and releases its owned snapshot canvas only after await", async () => {
    const idle: (() => void)[] = [];
    vi.stubGlobal("window", { requestIdleCallback: (callback: () => void) => { idle.push(callback); return idle.length; } });
    vi.stubGlobal("document", { documentElement: { style: { zoom: "" } } });
    const { node } = canvas();
    deps.paint.mockResolvedValue(node);
    let finish!: (value: ImageBitmap) => void;
    vi.stubGlobal("createImageBitmap", vi.fn(() => new Promise<ImageBitmap>((resolve) => { finish = resolve; })));
    const world = request();
    const result = requestPlace(world, true);
    idle.shift()!();
    await drain();
    expect(deps.paint.mock.calls[0][1].dpr).toBe(1.5);
    expect([node.width, node.height]).toEqual([180, 120]);
    deps.target.width = 121;
    const stale = bitmap();
    finish(stale);
    expect(await result).toBeNull();
    expect(stale.close).toHaveBeenCalledTimes(1);
    expect([node.width, node.height]).toEqual([0, 0]);
    expect(textures.has(placeTextureKey(world))).toBe(false);
    while (idle.length) idle.shift()!();
    await drain();
  });

  it.each(["blur", "ghost"] as const)("the %s copy keeps the source pinned through snapshot and carries its canonical world group", async (kind) => {
    const idle: (() => void)[] = [];
    vi.stubGlobal("window", { requestIdleCallback: (callback: () => void) => { idle.push(callback); return idle.length; } });
    const context = { filter: "none", scale: vi.fn(), translate: vi.fn(), drawImage: vi.fn() };
    const scratch = { width: 0, height: 0, getContext: () => context };
    vi.stubGlobal("document", {
      documentElement: { style: { zoom: "" } },
      createElement: () => scratch,
    });
    let finish!: (value: ImageBitmap) => void;
    vi.stubGlobal("createImageBitmap", vi.fn(() => new Promise<ImageBitmap>((resolve) => { finish = resolve; })));
    const world = request();
    const sharpKey = placeTextureKey(world);
    const sourceKey = kind === "ghost" ? placeTextureKey({ ...world, lite: true }) : sharpKey;
    const original = bitmap();
    textures.put(sourceKey, original, { worldGroup: sharpKey });
    const puts = vi.spyOn(textures, "put");
    const result = kind === "ghost" ? requestWorldGhost(world, [10, 20], true) : requestWorldBlur(sharpKey, 2, true, world);
    await drain();
    idle.shift()!();
    await drain();
    expect([scratch.width, scratch.height]).toEqual([90, 60]);
    expect(original.close).not.toHaveBeenCalled();
    textures.put("night-dark|pressure", bitmap(10_000, 10_000), { worldGroup: "pressure" });
    expect(textures.get(sourceKey)).toBe(original);
    expect(original.close).not.toHaveBeenCalled();
    if (kind === "blur") expect(context.filter).toBe("blur(3.38px)");
    const output = bitmap(90, 60);
    finish(output);
    const key = await result;
    expect(key).not.toBeNull();
    expect(puts).toHaveBeenCalledWith(key, output, { worldGroup: sharpKey });
    expect([scratch.width, scratch.height]).toEqual([0, 0]);
    expect(output.close).not.toHaveBeenCalled();
    if (kind === "ghost") expect(original.close).toHaveBeenCalledTimes(1);
    else expect(original.close).not.toHaveBeenCalled();
    await drain();
    while (idle.length) idle.shift()!();
    await drain();
  });
});
