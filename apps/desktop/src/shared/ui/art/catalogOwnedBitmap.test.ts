import { afterEach,describe,expect,it,vi } from "vitest";
const deps=vi.hoisted(()=>({source:vi.fn(),bake:vi.fn(),decode:vi.fn(),worker:false}));
vi.mock("./artworkDecoder",async(importOriginal)=>{const actual=await importOriginal<typeof import("./artworkDecoder")>();return {...actual,artworkSources:actual.createArtworkDecoder((url:string)=>deps.source(url))};});
vi.mock("../portal/effectsClient",()=>({effects:{supported:async()=>deps.worker,bake:deps.bake,decode:deps.decode}}));
import { catalogBitmap } from "./catalogImages";
function deferred<T>(){let resolve!:(value:T)=>void;const promise=new Promise<T>((yes)=>{resolve=yes;});return {promise,resolve};}
afterEach(()=>{deps.source.mockReset();deps.bake.mockReset();deps.decode.mockReset();deps.worker=false;vi.unstubAllGlobals();});
describe("catalog bitmap source ownership",()=>{
  it("uses a small source through pending resize and returns an independent owned bitmap",async()=>{
    const master={width:320,height:179,naturalWidth:320,naturalHeight:179,close:vi.fn()};deps.source.mockResolvedValue(master);
    const entered=deferred<void>(),pending=deferred<ImageBitmap>();const make=vi.fn((_source:unknown,..._args:unknown[])=>{entered.resolve();return pending.promise;});vi.stubGlobal("createImageBitmap",make);
    const task=catalogBitmap("sky-istanbul",100,80);await entered.promise;
    expect(deps.source.mock.calls[0][0]).toContain("thumbs/sky/istanbul.avif");expect(master.close).not.toHaveBeenCalled();
    expect(make.mock.calls[0]?.[0]).toBe(master);
    const output={width:100,height:80,close:vi.fn()} as unknown as ImageBitmap;pending.resolve(output);expect(await task).toBe(output);
    expect(master.close).toHaveBeenCalledTimes(1);expect(output.close).not.toHaveBeenCalled();
  });
  it("keeps each set's city its own source and never returns either master",async()=>{
    const sources:unknown[]=[];deps.source.mockImplementation(()=>{const image={width:2944,height:1648,naturalWidth:2944,naturalHeight:1648,close:vi.fn()};sources.push(image);return image;});
    const make=vi.fn(async()=>({width:800,height:450,close:vi.fn()}));vi.stubGlobal("createImageBitmap",make);
    const a=await catalogBitmap("sky-istanbul",800,450),b=await catalogBitmap("pixel-istanbul",800,450);
    expect(deps.source.mock.calls[0][0]).toContain("sky/istanbul.avif");expect(deps.source.mock.calls[1][0]).toContain("pixel/istanbul.avif");expect(a).not.toBe(sources[0]);expect(b).not.toBe(sources[1]);expect(a).not.toBe(b);
  });
  it("softens a full-size backdrop once in the effects worker, never Pixel's set, never without a radius",async()=>{
    deps.source.mockImplementation(()=>({width:2944,height:1648,naturalWidth:2944,naturalHeight:1648,close:vi.fn()}));
    const resized={width:800,height:450,close:vi.fn()} as unknown as ImageBitmap,soft={width:800,height:450,close:vi.fn()} as unknown as ImageBitmap;
    vi.stubGlobal("createImageBitmap",vi.fn(async()=>resized));deps.bake.mockResolvedValue(soft);
    expect(await catalogBitmap("night-paris",800,450,3)).toBe(soft);
    expect(deps.bake).toHaveBeenCalledWith({kind:"blur",width:800,height:450,downscale:1,radius:3,output:"full"},[resized]);
    expect(await catalogBitmap("pixel-paris",800,450,3)).toBe(resized);
    expect(await catalogBitmap("night-paris",800,450)).toBe(resized);
    expect(deps.bake).toHaveBeenCalledTimes(1);
  });
  it("decodes, crops and softens in the effects worker where there is one, never on the main thread",async()=>{
    deps.worker=true;vi.stubGlobal("document",{baseURI:"http://app.test/"});
    const make=vi.fn();vi.stubGlobal("createImageBitmap",make);
    const out={width:800,height:450,close:vi.fn()} as unknown as ImageBitmap;deps.decode.mockResolvedValue(out);
    expect(await catalogBitmap("night-paris",800,450,3)).toBe(out);
    const request=deps.decode.mock.calls[0][0];
    expect(request.source).toMatch(/^http:\/\/app\.test\/.*night\/paris\.avif/);
    expect(request).toMatchObject({width:800,height:450,soften:3});
    for(const edge of [request.crop.x,request.crop.y,request.crop.x+request.crop.w,request.crop.y+request.crop.h])expect(edge).toBeGreaterThanOrEqual(0);
    expect(request.crop.x+request.crop.w).toBeLessThanOrEqual(1);
    await catalogBitmap("pixel-paris",100,80,3);
    expect(deps.decode.mock.calls[1][0].source).toContain("thumbs/pixel/paris.avif");
    expect(deps.decode.mock.calls[1][0].soften).toBe(0);
    expect(make).not.toHaveBeenCalled();expect(deps.source).not.toHaveBeenCalled();
  });
});
