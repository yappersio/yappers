import { describe,expect,it } from "vitest";
import { catalogCoverCrop,catalogSource,catalogThumbnail } from "./catalogImages";
describe("catalog source routing",()=>{
  it("uses only the small build asset for thumbnail cards",()=>{
    const thumb=catalogThumbnail("city-istanbul","sky-light");expect(thumb).toContain("thumbs/sky/istanbul.avif");
    expect(catalogThumbnail("abstract-17","night-dark")).toBeNull();
  });
  it("refuses unavailable look/id pairs before a source decode",async()=>{
    await expect(catalogSource("region-europe","sky-light")).rejects.toThrow("Unavailable catalog image");
  });
  it("centres crops without a Tokyo or Istanbul framing exception",()=>{
    const crop=catalogCoverCrop(256,256);expect(crop.sx).toBeCloseTo(648);expect(crop.sy).toBeCloseTo(0);expect(crop.sw).toBeCloseTo(1648);expect(crop.sh).toBeCloseTo(1648);
    expect(()=>catalogCoverCrop(0,10)).toThrow(RangeError);
  });
});
