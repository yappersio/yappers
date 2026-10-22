import { describe,expect,it } from "vitest";
import { catalogCoverCrop,catalogThumbnail } from "./catalogImages";
describe("catalog source routing",()=>{
  it("uses only the small build asset for thumbnail cards, for every set",()=>{
    expect(catalogThumbnail("sky-istanbul")).toContain("thumbs/sky/istanbul.avif");
    expect(catalogThumbnail("relay-abstract-17")).toContain("thumbs/relay/abstract-17.avif");
    expect(catalogThumbnail("generative-20")).toContain("thumbs/shared/generative-20.avif");
  });
  it("centres a crop without a focal point and keeps the focal point in frame on a portrait box",()=>{
    const crop=catalogCoverCrop(256,256);expect(crop.sx).toBeCloseTo(648);expect(crop.sy).toBeCloseTo(0);expect(crop.sw).toBeCloseTo(1648);expect(crop.sh).toBeCloseTo(1648);
    const portrait=catalogCoverCrop(375,812,{x:.15,y:.5});
    expect(portrait.sy).toBeCloseTo(0);expect((portrait.sx+portrait.sw/2)/2944).toBeCloseTo(.15,5);
    const edge=catalogCoverCrop(375,812,{x:.02,y:.5});expect(edge.sx).toBe(0);
    const right=catalogCoverCrop(375,812,{x:.99,y:.5});expect(right.sx+right.sw).toBeCloseTo(2944);
    expect(()=>catalogCoverCrop(0,10)).toThrow(RangeError);
  });
});
