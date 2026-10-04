import { describe, expect, it } from "vitest";
import { portalPreparationKey } from "./portalPreparationKey";
const viewport = { w:1767,h:1034,dpr:1.25 };
const geometry = { nav:{rect:{x:194,y:124,width:260,height:898}},stage:{rect:{x:466,y:124,width:1287,height:898}},context:{rect:{x:1753,y:124,width:0,height:898}} };
describe("Horizon prepared geometry identity", () => {
  it("invalidates the closed-stage preparation when Members reserves width at the same viewport", () => {
    const open = { ...geometry, stage:{rect:{...geometry.stage.rect,width:985}}, context:{rect:{x:1463,y:124,width:290,height:898}} };
    expect(portalPreparationKey(viewport,"horizon-dark",open,true)).not.toBe(portalPreparationKey(viewport,"horizon-dark",geometry,true));
    expect(portalPreparationKey(viewport,"horizon-dark",geometry,true)).toBe(portalPreparationKey(viewport,"horizon-dark",structuredClone(geometry),true));
  });
  it("invalidates a genuine viewport/DPR change but keeps every other pack's original key", () => {
    expect(portalPreparationKey({...viewport,w:1060},"horizon-dark",geometry,true)).not.toBe(portalPreparationKey(viewport,"horizon-dark",geometry,true));
    expect(portalPreparationKey({...viewport,dpr:2},"horizon-dark",geometry,true)).not.toBe(portalPreparationKey(viewport,"horizon-dark",geometry,true));
    expect(portalPreparationKey(viewport,"sky-light",geometry,false)).toBe("1767x1034@1.25:sky-light");
  });
});
