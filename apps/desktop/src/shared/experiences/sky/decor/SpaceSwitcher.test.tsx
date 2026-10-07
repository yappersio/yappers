import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { artworkBitmaps } from "../../../ui/art/artworkBitmapCache";
import { acquireCatalogCrop } from "./SpaceSwitcher";
const source = vi.hoisted(() => ({ load: vi.fn() }));
vi.mock("../../../ui/art/catalogImages",()=>({catalogBitmap:(id:string,look:string,w:number,h:number)=>source.load(id,look,w,h)}));
function bitmap(w: number, h: number) { return { width: w, height: h, close: vi.fn() } as unknown as ImageBitmap; }
function deferred<T>() { let resolve!: (value: T) => void; const promise = new Promise<T>((yes) => { resolve = yes; }); return { promise, resolve }; }
beforeEach(() => { artworkBitmaps.clear(); source.load.mockReset(); });
afterEach(() => { artworkBitmaps.clear(); vi.unstubAllGlobals(); });

describe("Sky leased window crops", () => {
  it("preserves the CSS framing, bleed and DPR while handing back a small owned output", async () => {
    const output=bitmap(100,88);source.load.mockResolvedValue(output);
    const lease=acquireCatalogCrop("city-copenhagen","window",42,42,8,2,"sky-light");
    expect(await lease.ready).toBe(output);expect(source.load).toHaveBeenCalledExactlyOnceWith("city-copenhagen","sky-light",100,88);
    expect(output.close).not.toHaveBeenCalled();lease.release();
  });
  it("shares a crop and keeps a sibling lease alive through cache retirement", async () => {
    const output=bitmap(84,84);source.load.mockResolvedValue(output);
    const a=acquireCatalogCrop("city-istanbul","peek",42,42,0,2,"sky-light");
    const b=acquireCatalogCrop("city-istanbul","peek",42,42,0,2,"sky-light");
    await a.ready;await b.ready;expect(source.load).toHaveBeenCalledTimes(1);
    a.release(); artworkBitmaps.clear();
    expect(output.close).not.toHaveBeenCalled();
    await b.borrow((held) => expect(held).toBe(output));
    b.release(); expect(output.close).toHaveBeenCalledTimes(1);
  });
  it("closes an abandoned late crop without corrupting a newer same-key crop or the active shared output", async () => {
    const entered=deferred<void>(),old=deferred<ImageBitmap>(),fresh=deferred<ImageBitmap>();
    source.load.mockImplementationOnce(()=>{entered.resolve();return old.promise;}).mockImplementationOnce(()=>fresh.promise);
    const abandoned = acquireCatalogCrop("city-copenhagen", "peek", 42, 42, 0, 1,"sky-light");
    await entered.promise; abandoned.release();
    const replacement = acquireCatalogCrop("city-copenhagen", "peek", 42, 42, 0, 1,"sky-light");
    const current = bitmap(42, 42); fresh.resolve(current); await replacement.ready;
    const late = bitmap(42, 42); old.resolve(late); await abandoned.ready;
    expect(late.close).toHaveBeenCalledTimes(1);
    const again = acquireCatalogCrop("city-copenhagen", "peek", 42, 42, 0, 1,"sky-light");
    expect(await again.ready).toBe(current); expect(source.load).toHaveBeenCalledTimes(2);
    expect(current.close).not.toHaveBeenCalled(); again.release(); replacement.release();
  });
});
