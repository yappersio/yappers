import { describe, expect, it } from "vitest";
import { enCatalog } from "../../../i18n/catalogs/en";
import { trCatalog } from "../../../i18n/catalogs/tr";
import { LOOKS } from "../../theme/experiences";
import { getThemePack, packFonts } from "../../theme/packRegistry";
import { catalogImage, LOOK_DEFAULT_IMAGE } from "../../ui/art/catalogModel";
import { catalogLabel } from "../../ui/art/catalogChoices";

describe("Threshold's registration", () => {
  it("is native dark, with a black catalog default and its own small display face", () => {
    expect(LOOKS["terminal-dark"]).toMatchObject({ experience: "terminal", scheme: "dark", native: true });
    expect(catalogImage(LOOK_DEFAULT_IMAGE["terminal-dark"])).toMatchObject({ name: "black", asset: "shared/black.svg", thumbnail: "shared/black.svg" });
    expect(packFonts("terminal")).toEqual(['400 24px "Threshold Grid"']);
    expect(getThemePack("terminal").palettes["terminal-dark"].spaceAccents).toEqual(["var(--hub-terminal-paper)"]);
    expect(enCatalog.appearance.experiences.terminal).toMatchObject({ name: "Threshold", lang: "en" });
    expect(trCatalog.appearance.experiences.terminal).toMatchObject({ name: "Eşik", lang: "tr" });
    expect([enCatalog, trCatalog].map(copy =>
      catalogLabel(catalogImage(LOOK_DEFAULT_IMAGE["terminal-dark"]), copy.backdrops))).toEqual(["Black", "Siyah"]);
  });
});
