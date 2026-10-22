import { afterEach, describe, expect, it, vi } from "vitest";
import { coverPosition, createHeaderImageCache, headerImagePlacement, observeHeaderImage, type HeaderImageLease, type HeaderImageSpec } from "./artworkHeaderCrop";

const source = vi.hoisted(() => ({ load: vi.fn() }));
vi.mock("./artworkDecoder", async (importOriginal) => {
  const actual = await importOriginal<typeof import("./artworkDecoder")>();
  return { ...actual, artworkSources: actual.createArtworkDecoder((url: string) => source.load(url)) };
});
function deferred<T>() {
  let resolve!: (value: T) => void;
  let reject!: (reason: unknown) => void;
  const promise = new Promise<T>((yes, no) => { resolve = yes; reject = no; });
  return { promise, resolve, reject };
}
const spec = (source = "one", boxWidth = 240): HeaderImageSpec => ({ source, sourceWidth: 2944, sourceHeight: 1648,
  boxWidth, boxHeight: 137, dpr: 1, framing: { positionX: .66, positionY: .22, displayHeight: 262 }, soften: 0 });
afterEach(() => vi.unstubAllGlobals());

describe("generic header geometry", () => {
  it("matches original CSS percentage placement for both framings across widths and DPR", () => {
    for (const [px, py, height] of [[.66, .22, 262], [.52, .40, 250]]) {
      for (const width of [180, 240, 320, 520]) for (const dpr of [1, 2]) {
        const placement = headerImagePlacement({ ...spec("url", width), dpr,
          framing: { positionX: px, positionY: py, displayHeight: height } });
        const imageWidth = height * (2944 / 1648);
        expect(placement.left).toBeCloseTo((width - imageWidth) * px, 10);
        expect(placement.top).toBeCloseTo((137 - height) * py, 10);
        expect(placement.width).toBeCloseTo(imageWidth, 10);
        expect(placement.outputWidth).toBe(width * dpr);
        expect(placement.outputHeight).toBe(137 * dpr);
      }
    }
  });
  it("leaves a positive transparent margin for a box wider than the displayed source", () => {
    const placement = headerImagePlacement(spec("url", 520));
    expect(placement.left).toBeGreaterThan(0);
    expect(placement.left + placement.width).toBeLessThan(520);
    expect(placement.height).toBe(262);
  });
  it("rejects invalid geometry rather than making a wrong-sized image", () => {
    expect(() => headerImagePlacement({ ...spec(), dpr: 0 })).toThrow(RangeError);
    expect(() => headerImagePlacement({ ...spec(), sourceWidth: Number.NaN })).toThrow(RangeError);
  });
});

describe("header URL ownership", () => {
  it("keeps active/retired encoded bytes counted and never revokes a sibling's URL", async () => {
    const revoke = vi.fn(); let next = 0;
    const cache = createHeaderImageCache({ maxEntries: 1, budgetBytes: 3, make: async () => new Blob(["four"]),
      createUrl: () => `blob:${++next}`, revokeUrl: revoke });
    const a = cache.acquire(spec()); const sibling = cache.acquire(spec());
    expect(await a.ready).toBe(await sibling.ready);
    cache.clear();
    const b = cache.acquire(spec("two")); await b.ready;
    expect(cache.bytes()).toBe(8);
    a.release(); a.release();
    expect(revoke).not.toHaveBeenCalled();
    sibling.release();
    expect(revoke).toHaveBeenCalledExactlyOnceWith("blob:1");
    expect(cache.bytes()).toBe(4);
    b.release(); expect(revoke).toHaveBeenCalledTimes(2);
    expect(cache.bytes()).toBe(0);
  });
  it("retires cancelled pending generations without removing a new same-key result", async () => {
    const oldJob = deferred<Blob>(); const newJob = deferred<Blob>();
    const make = vi.fn().mockReturnValueOnce(oldJob.promise).mockReturnValueOnce(newJob.promise);
    const revoke = vi.fn(); let next = 0;
    const cache = createHeaderImageCache({ maxEntries: 1, budgetBytes: 100, make,
      createUrl: () => `blob:${++next}`, revokeUrl: revoke });
    const old = cache.acquire(spec()); old.release();
    const fresh = cache.acquire(spec());
    newJob.resolve(new Blob(["new"])); expect(await fresh.ready).toBe("blob:1");
    oldJob.resolve(new Blob(["old"])); expect(await old.ready).toBe("blob:2");
    expect(old.isActive()).toBe(false);
    expect(revoke).toHaveBeenCalledExactlyOnceWith("blob:2");
    const same = cache.acquire(spec()); expect(await same.ready).toBe("blob:1");
    expect(make).toHaveBeenCalledTimes(2);
    same.release(); fresh.release(); cache.clear();
  });
  it("passes the original failure and allows retry; fulfilled ready stays fulfilled after release", async () => {
    const failure = new Error("encode failed");
    const make = vi.fn().mockRejectedValueOnce(failure).mockResolvedValue(new Blob(["ok"]));
    const revoke = vi.fn();
    const cache = createHeaderImageCache({ maxEntries: 0, budgetBytes: 0, make,
      createUrl: () => "blob:live", revokeUrl: revoke });
    const failed = cache.acquire(spec()); await expect(failed.ready).rejects.toBe(failure); failed.release();
    const current = cache.acquire(spec()); await current.ready; current.release();
    await expect(current.ready).resolves.toBe("blob:live");
    expect(current.isActive()).toBe(false);
    expect(revoke).toHaveBeenCalledExactlyOnceWith("blob:live");
    expect(make).toHaveBeenCalledTimes(2);
  });
  it("holds the master and scratch through native PNG encode, releasing only after settlement", async () => {
    const master = { width: 2944, height: 1648, close: vi.fn() } as unknown as ImageBitmap;
    source.load.mockReset().mockResolvedValue(master);
    const draw = vi.fn(); const entered = deferred<void>();
    let finish!: BlobCallback;
    const canvas = { width: 0, height: 0, getContext: () => ({ drawImage: draw }),
      toBlob: (callback: BlobCallback, type: string) => { expect(type).toBe("image/png"); finish = callback; entered.resolve(); } };
    vi.stubGlobal("document", { createElement: () => canvas });
    const revoke = vi.fn();
    const cache = createHeaderImageCache({ maxEntries: 0, budgetBytes: 0,
      createUrl: () => "blob:header", revokeUrl: revoke });
    const input = { ...spec("catalog.avif", 520), dpr: 2 };
    const lease = cache.acquire(input); await entered.promise;
    expect(master.close).not.toHaveBeenCalled();
    expect([canvas.width, canvas.height]).toEqual([1040, 274]);
    const imageWidth = 262 * 2944 / 1648;
    expect(draw).toHaveBeenCalledExactlyOnceWith(master, (520 - imageWidth) * .66 * 2,
      (137 - 262) * .22 * 2, imageWidth * 2, 524);
    finish(new Blob(["png"])); expect(await lease.ready).toBe("blob:header");
    expect(master.close).toHaveBeenCalledTimes(1);
    expect([canvas.width, canvas.height]).toEqual([0, 0]);
    expect(revoke).not.toHaveBeenCalled(); lease.release();
    expect(revoke).toHaveBeenCalledExactlyOnceWith("blob:header");
  });
});

describe("header replacement controller", () => {
  it("retains the old adopted URL until the new one is installed synchronously", async () => {
    const jobs = [deferred<Blob>(), deferred<Blob>()]; let index = 0, url = 0;
    const events: string[] = [];
    const cache = createHeaderImageCache({ maxEntries: 0, budgetBytes: 0, make: () => jobs[index++].promise,
      createUrl: () => `blob:${++url}`, revokeUrl: (url) => events.push(`revoke:${url}`) });
    let resize!: (w: number, h: number) => void; const stop = vi.fn();
    const input = spec(); const { boxWidth: _w, boxHeight: _h, ...source } = input;
    const owner = observeHeaderImage({} as HTMLElement, source, (url) => events.push(`adopt:${url}`), {
      cache, observe: (_element, resized) => { resize = resized; return stop; },
    });
    resize(240, 137); jobs[0].resolve(new Blob(["a"]));
    // Await the actual shared entry, rather than a guessed number of microtasks.
    const first = cache.acquire(input); await first.ready; first.release();
    owner.update({ ...source, source: "two" });
    expect(events).toEqual(["adopt:blob:1"]);
    jobs[1].resolve(new Blob(["b"]));
    const second = cache.acquire({ ...input, source: "two" }); await second.ready; second.release();
    expect(events).toEqual(["adopt:blob:1", "adopt:blob:2", "revoke:blob:1"]);
    owner.dispose(); owner.dispose();
    expect(stop).toHaveBeenCalledTimes(1);
    expect(events.at(-1)).toBe("revoke:blob:2");
  });
  it("ignores A -> B -> A late results without revoking the newly adopted URL", async () => {
    const jobs = [deferred<Blob>(), deferred<Blob>(), deferred<Blob>()]; let index = 0, url = 0;
    const revoke = vi.fn(), adopt = vi.fn();
    const cache = createHeaderImageCache({ maxEntries: 0, budgetBytes: 0, make: () => jobs[index++].promise,
      createUrl: () => `blob:${++url}`, revokeUrl: revoke });
    let resize!: (w: number, h: number) => void;
    const input = spec(); const { boxWidth: _w, boxHeight: _h, ...source } = input;
    const handles: HeaderImageLease[] = [];
    const owner = observeHeaderImage({} as HTMLElement, source, adopt,
      { cache: { acquire(input) { const lease = cache.acquire(input); handles.push(lease); return lease; } },
        observe: (_node, resized) => { resize = resized; return () => undefined; } });
    resize(240, 137); owner.update({ ...source, source: "two" }); owner.update(source);
    const fresh = cache.acquire(input);
    jobs[2].resolve(new Blob(["fresh"])); await fresh.ready; fresh.release();
    expect(adopt).toHaveBeenCalledExactlyOnceWith("blob:1");
    jobs[0].resolve(new Blob(["old A"])); jobs[1].resolve(new Blob(["old B"]));
    await Promise.all(handles.map((handle) => handle.ready));
    expect(adopt).toHaveBeenCalledTimes(1);
    expect(revoke).not.toHaveBeenCalledWith("blob:1");
    expect(revoke).toHaveBeenCalledTimes(2);
    owner.dispose();
    expect(revoke).toHaveBeenCalledWith("blob:1");
  });
  it("does not adopt an already fulfilled cache promise if cleanup runs before its continuation", async () => {
    const cache = createHeaderImageCache({ maxEntries: 1, budgetBytes: 100, make: async () => new Blob(["ready"]),
      createUrl: () => "blob:ready", revokeUrl: vi.fn() });
    const warm = cache.acquire(spec()); await warm.ready;
    let resize!: (w: number, h: number) => void; const adopt = vi.fn();
    const { boxWidth: _w, boxHeight: _h, ...source } = spec();
    const owner = observeHeaderImage({} as HTMLElement, source, adopt,
      { cache, observe: (_node, resized) => { resize = resized; return () => undefined; } });
    resize(240, 137); owner.dispose(); warm.release();
    await warm.ready;
    expect(adopt).not.toHaveBeenCalled(); cache.clear();
  });
});

describe("catalog cover opt-in",()=>{
  it("uses each observed box's cover framing with unchanged DPR and releases pending/adopted owners",async()=>{
    const made:HeaderImageSpec[]=[];const release=vi.fn();let resize!:(width:number,height:number)=>void;
    const cache={acquire:(next:HeaderImageSpec)=>{made.push(next);return {ready:Promise.resolve("blob:cover"),isActive:()=>true,release};}};
    const element={} as HTMLElement;
    const controller=observeHeaderImage(element,{source:"catalog-url",sourceWidth:2944,sourceHeight:1648,dpr:2,fit:"cover",framing:{positionX:.5,positionY:.5,displayHeight:1},soften:0},()=>undefined,{cache,observe:(_element,callback)=>{resize=callback;return ()=>undefined;}});
    resize(180,137);await Promise.resolve();resize(520,137);await Promise.resolve();
    expect(made[0]).toMatchObject({boxWidth:180,boxHeight:137,dpr:2,framing:{positionX:.5,positionY:.5,displayHeight:137}});
    expect(made[1].framing.displayHeight).toBeCloseTo(520*1648/2944,9);expect(headerImagePlacement(made[1]).left).toBeCloseTo(0,9);expect(headerImagePlacement(made[1]).outputWidth).toBe(1040);
    controller.dispose();expect(release).toHaveBeenCalledTimes(2);
  });
});

describe("cover focal points",()=>{
  it("centres the focus when it fits, clamps it to the image edge, and centres a fully visible axis",()=>{
    expect(coverPosition(.5,.25)).toBeCloseTo(.5,10);
    expect(coverPosition(.3,.4)).toBeCloseTo((.3-.2)/.6,10);
    expect(coverPosition(.05,.4)).toBe(0);expect(coverPosition(.98,.4)).toBe(1);
    expect(coverPosition(.1,1)).toBe(.5);
  });
  it("frames a portrait box around the focal point instead of the centre",async()=>{
    const made:HeaderImageSpec[]=[];let resize!:(width:number,height:number)=>void;
    const cache={acquire:(next:HeaderImageSpec)=>{made.push(next);return {ready:Promise.resolve("blob:focus"),isActive:()=>true,release:()=>undefined};}};
    const controller=observeHeaderImage({} as HTMLElement,{source:"catalog-url",sourceWidth:2944,sourceHeight:1648,dpr:1,fit:"cover",framing:{positionX:.15,positionY:.5,displayHeight:1},soften:2},()=>undefined,{cache,observe:(_element,callback)=>{resize=callback;return ()=>undefined;}});
    resize(375,812);await Promise.resolve();
    const placement=headerImagePlacement(made[0]);const visible=375/placement.width;
    expect(-placement.left/placement.width+visible/2).toBeCloseTo(.15,2);expect(made[0].soften).toBe(2);
    controller.dispose();
  });
});
