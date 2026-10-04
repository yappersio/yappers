import {renderToStaticMarkup} from "react-dom/server";
import {describe, expect, it} from "vitest";
import {I18nProvider} from "../../i18n/I18nProvider";
import {byRole} from "../../test/markup";
import {HorizonDockMotionContext, type DockMotion} from "../../shared/experiences/horizon/decor/contextDockMotion";
import {ContextColumn} from "./ContextColumn";

const retained:DockMotion = {mounted:true,attach:() => {},layout:() => {},exitStyle:() => ({position:"absolute",left:700,top:124,width:290,height:600})};
function render(motion:DockMotion | null, mode:"none"|"docked"|"overlay", locale:"en"|"tr") {
  return renderToStaticMarkup(<I18nProvider initialPreference={locale} systemLanguages={[locale]}>
    <HorizonDockMotionContext.Provider value={motion}>
      <ContextColumn mode={mode} title={locale === "en" ? "Members" : "Üyeler"} host={null} shown={false} onShownChange={() => {}} regionRef={() => {}} />
    </HorizonDockMotionContext.Provider>
  </I18nProvider>);
}
describe("Horizon context exit ownership", () => {
  it.each(["en","tr"] as const)("keeps the exiting named dock outside layout flow and inaccessible (%s)", (locale) => {
    const html = render(retained,"docked",locale);
    const dock = byRole(html,"complementary",locale === "en" ? "Members" : "Üyeler");
    expect(dock?.attrs["aria-hidden"]).toBe("true");
    expect(dock?.attrs.inert).toBe("");
    expect(html).toContain("position:absolute;left:700px;top:124px;width:290px;height:600px");
  });
  it("default closed dock and narrow overlay ignore retained dock state", () => {
    expect(byRole(render(null,"none","en"),"complementary")).toBeNull();
    expect(byRole(render(null,"docked","en"),"complementary")).toBeNull();
    expect(byRole(render(retained,"overlay","en"),"complementary")).toBeNull();
  });
  it("retains the inaccessible dock shell when the route removes its ContextSlot declaration", () => {
    const dock = byRole(render(retained,"none","en"),"complementary","Members");
    expect(dock?.attrs["aria-hidden"]).toBe("true");
    expect(dock?.attrs.inert).toBe("");
  });
});
