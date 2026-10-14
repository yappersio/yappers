import { describe, expect, it } from "vitest";
import { sharedContentMessages as en } from "../../i18n/catalogs/en/sharedContent";
import { sharedContentMessages as tr } from "../../i18n/catalogs/tr/sharedContent";

describe("group shared-content copy",()=>{
  it("names the group without a channel marker in both languages",()=>{expect(en.titleGroup("Circle")).toBe("Shared in Circle");expect(tr.titleGroup("Çember")).toBe("Çember grubunda paylaşılanlar");});
  it("keeps empty and end descriptions about groups",()=>{expect(en.emptyDetail("files","group")).toContain("this group");expect(en.end("group")).toContain("this group");expect(tr.emptyDetail("files","group")).toContain("Bu grupta");expect(tr.end("group")).toContain("Bu gruptaki");});
});
