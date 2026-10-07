import { afterEach,describe,expect,it,vi } from "vitest";
const deps=vi.hoisted(()=>({source:vi.fn()}));
vi.mock("./artworkDecoder",async(importOriginal)=>{const actual=await importOriginal<typeof import("./artworkDecoder")>();return {...actual,artworkSources:actual.createArtworkDecoder((url:string)=>deps.source(url))};});
import { catalogBitmap } from "./catalogImages";
function deferred<T>(){let resolve!:(value:T)=>void;const promise=new Promise<T>((yes)=>{resolve=yes;});return {promise,resolve};}
afterEach(()=>{deps.source.mockReset();vi.unstubAllGlobals();});
describe("catalog bitmap source ownership",()=>{
  it("uses a small source through pending resize and returns an independent owned bitmap",async()=>{
    const master={width:320,height:179,naturalWidth:320,naturalHeight:179,close:vi.fn()};deps.source.mockResolvedValue(master);
    const entered=deferred<void>(),pending=deferred<ImageBitmap>();const make=vi.fn((_source:unknown,..._args:unknown[])=>{entered.resolve();return pending.promise;});vi.stubGlobal("createImageBitmap",make);
    const task=catalogBitmap("city-istanbul","sky-light",100,80);await entered.promise;
    expect(deps.source.mock.calls[0][0]).toContain("thumbs/sky/istanbul.avif");expect(master.close).not.toHaveBeenCalled();
    expect(make.mock.calls[0]?.[0]).toBe(master);
    const output={width:100,height:80,close:vi.fn()} as unknown as ImageBitmap;pending.resolve(output);expect(await task).toBe(output);
    expect(master.close).toHaveBeenCalledTimes(1);expect(output.close).not.toHaveBeenCalled();
  });
  it("separates the same semantic city across look sources and never returns either master",async()=>{
    const sources:unknown[]=[];deps.source.mockImplementation(()=>{const image={width:2944,height:1648,naturalWidth:2944,naturalHeight:1648,close:vi.fn()};sources.push(image);return image;});
    const make=vi.fn(async()=>({width:800,height:450,close:vi.fn()}));vi.stubGlobal("createImageBitmap",make);
    const a=await catalogBitmap("city-istanbul","sky-light",800,450),b=await catalogBitmap("city-istanbul","pixel-dark",800,450);
    expect(deps.source.mock.calls[0][0]).toContain("sky/istanbul.avif");expect(deps.source.mock.calls[1][0]).toContain("pixel/istanbul.avif");expect(a).not.toBe(sources[0]);expect(b).not.toBe(sources[1]);expect(a).not.toBe(b);
  });
});
