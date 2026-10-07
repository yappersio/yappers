import { describe,expect,it } from "vitest";
import { LOOK_IDS } from "../../theme/experiences";
import { catalogForLook,catalogImage,defaultCatalogImage,isCatalogImageId } from "./catalogModel";
describe("whole built-in catalog",()=>{
  it("has every per-look image with own abstracts, Horizon regions and shared Generative URLs",()=>{
    const expected={"sky-light":38,"sky-dark":38,"night-dark":42,"lens-light":44,"lens-dark":44,"horizon-dark":49,"pixel-light":43,"pixel-dark":43,"relay-dark":48};
    for(const look of LOOK_IDS){const images=catalogForLook(look);expect(images).toHaveLength(expected[look]);expect(new Set(images.map((entry)=>entry.id)).size).toBe(images.length);expect(images.filter((entry)=>entry.group==="cities")).toHaveLength(11);}
    expect(catalogImage("abstract-13","lens-dark")?.asset).toBe("lens/abstract-13.avif");
    expect(catalogImage("abstract-11","night-dark")?.asset).toBe("night/abstract-11.avif");
    expect(catalogImage("abstract-17","relay-dark")?.asset).toBe("relay/abstract-17.avif");
    expect(catalogImage("region-anatolia","horizon-dark")?.asset).toBe("horizon/region-anatolia.avif");
    expect(catalogImage("city-istanbul","horizon-dark")?.asset).toBe("sky/istanbul.avif");
    for(const look of LOOK_IDS)expect(catalogImage("generative-20",look)?.asset).toBe("shared/generative-20.avif");
  });
  it("puts dark Generative01-12 first in dark schemes and light13-20 first in light schemes",()=>{
    expect(catalogForLook("lens-dark").filter((entry)=>entry.group==="generative").map((entry)=>entry.ordinal)).toEqual([1,2,3,4,5,6,7,8,9,10,11,12,13,14,15,16,17,18,19,20]);
    expect(catalogForLook("lens-light").filter((entry)=>entry.group==="generative").map((entry)=>entry.ordinal)).toEqual([13,14,15,16,17,18,19,20,1,2,3,4,5,6,7,8,9,10,11,12]);
  });
  it("picks a canonical image by id, stable across reload and the two schemes of a family",()=>{
    for(const look of LOOK_IDS)expect(catalogForLook(look).some((entry)=>entry.id===defaultCatalogImage("space-1",look).id)).toBe(true);
    expect(defaultCatalogImage("space-1","sky-light")).toEqual(defaultCatalogImage("space-1","sky-dark"));
    expect(defaultCatalogImage("space-1","lens-light")).toEqual(defaultCatalogImage("space-1","lens-dark"));
  });
  it("keeps unsupported family ids unavailable and rejects unknown/unbounded keys",()=>{
    expect(catalogImage("region-europe","sky-light")).toBeNull();expect(catalogImage("abstract-17","night-dark")).toBeNull();
    for(const value of ["city-tokyo","abstract-99","unknown","x".repeat(41),null])expect(isCatalogImageId(value)).toBe(false);
  });
});
