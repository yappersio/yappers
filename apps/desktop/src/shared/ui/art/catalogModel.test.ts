import { describe,expect,it } from "vitest";
import { LOOK_IDS,LOOKS } from "../../theme/experiences";
import { CATALOG,CATALOG_IDS,LOOK_DEFAULT_IMAGE,SET_SOFTENED,catalogImage,catalogSet,isCatalogImageId,seededCatalogImage } from "./catalogModel";
describe("look-independent built-in catalog",()=>{
  it("holds exactly the 143 images, each once, with its own asset and thumbnail",()=>{
    expect(CATALOG).toHaveLength(143);expect(new Set(CATALOG_IDS).size).toBe(143);
    expect(new Set(CATALOG.map((image)=>image.asset)).size).toBe(143);
    expect(Object.fromEntries((["sky","night","lens","horizon","pixel","relay","shared","terminal"] as const).map((set)=>[set,catalogSet(set).length])))
      .toEqual({sky:18,night:22,lens:13,horizon:18,pixel:23,relay:28,shared:20,terminal:1});
    expect(catalogImage("sky-istanbul")).toMatchObject({set:"sky",kind:"city",name:"istanbul",asset:"sky/istanbul.avif",thumbnail:"thumbs/sky/istanbul.avif"});
    expect(catalogImage("horizon-region-anatolia")).toMatchObject({set:"horizon",kind:"region",name:"anatolia",asset:"horizon/region-anatolia.avif"});
    expect(catalogImage("relay-abstract-17")).toMatchObject({set:"relay",kind:"abstract",ordinal:17,asset:"relay/abstract-17.avif"});
    expect(catalogImage("generative-12")).toMatchObject({set:"shared",kind:"abstract",ordinal:12,scheme:"dark",asset:"shared/generative-12.avif"});
    expect(catalogImage("generative-13").scheme).toBe("light");
  });
  it("gives every image a focal point inside the picture",()=>{
    for(const image of CATALOG){expect(image.focus.x).toBeGreaterThan(0);expect(image.focus.x).toBeLessThan(1);expect(image.focus.y).toBeGreaterThan(0);expect(image.focus.y).toBeLessThan(1);}
    expect(catalogImage("pixel-istanbul").focus.x).toBeLessThan(.3);
  });
  it("defaults every look to an image of its own set, Open Sky to the red-sun abstracts in both schemes",()=>{
    for(const look of LOOK_IDS)expect(catalogImage(LOOK_DEFAULT_IMAGE[look]).set).toBe(LOOKS[look].experience);
    expect([LOOK_DEFAULT_IMAGE["sky-light"],LOOK_DEFAULT_IMAGE["sky-dark"]]).toEqual(["sky-abstract-01","sky-abstract-03"]);
  });
  it("keeps pixel and one-bit art crisp",()=>{
    expect(Object.entries(SET_SOFTENED).filter(([,soft])=>!soft).map(([set])=>set)).toEqual(["pixel","terminal"]);
  });
  it("seeds a stable image of the look's own set",()=>{
    for(const look of LOOK_IDS){const id=seededCatalogImage("space-1",look);expect(id).toBe(seededCatalogImage("space-1",look));expect(catalogImage(id).set).toBe(LOOKS[look].experience);}
    expect(seededCatalogImage("space-1","sky-light")).toBe(seededCatalogImage("space-1","sky-dark"));
  });
  it("rejects retired, unknown and unbounded keys",()=>{
    for(const value of ["city-istanbul","abstract-03","region-europe","scene-0","sky-tokyo","x".repeat(41),null,42])expect(isCatalogImageId(value)).toBe(false);
  });
});
