import { describe, expect, it } from "vitest";

import { scopedSpacesMessages as de } from "../../i18n/catalogs/de/scopedSpaces";
import { scopedSpacesMessages as en } from "../../i18n/catalogs/en/scopedSpaces";
import { scopedSpacesMessages as es } from "../../i18n/catalogs/es/scopedSpaces";
import { scopedSpacesMessages as fr } from "../../i18n/catalogs/fr/scopedSpaces";
import { scopedSpacesMessages as ptBR } from "../../i18n/catalogs/pt-BR/scopedSpaces";
import { scopedSpacesMessages as tr } from "../../i18n/catalogs/tr/scopedSpaces";
import { pendingJoinHoverText } from "./SpaceHover";

describe("pendingJoinHoverText", () => {
  it("says what a pending Space waits for", () => {
    expect(pendingJoinHoverText(en, "waiting")).toBe("Waiting for someone to let you in");
    expect(pendingJoinHoverText(en, "waitingForMember")).toBe("Waiting for a member to come online to let you in");
    expect(pendingJoinHoverText(en, "declined")).toBe("Your request was declined");
    expect(pendingJoinHoverText(tr, "waiting")).toBe("Birinin seni içeri almasını bekliyorsun");
  });

  it("says nothing for a Space that is here", () => {
    expect(pendingJoinHoverText(en, null)).toBeNull();
    expect(pendingJoinHoverText(en, undefined)).toBeNull();
  });

  it("has its own line in every language, never the sync state's words", () => {
    for (const text of [en, tr, de, es, fr, ptBR]) {
      const lines = (["waiting", "waitingForMember", "declined"] as const).map((state) => pendingJoinHoverText(text, state));
      expect(new Set(lines).size).toBe(3);
      for (const line of lines) expect(line).toMatch(/\S/);
    }
  });
});
