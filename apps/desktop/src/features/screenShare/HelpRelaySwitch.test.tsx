import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";

import { I18nProvider } from "../../i18n/I18nProvider";
import { byRole, isChecked, parseMarkup, textContent } from "../../test/markup";

import { HelpRelaySwitchView } from "./HelpRelaySwitch";
import type { HelpRelayState } from "./helpRelayStore";

function render(state: Partial<HelpRelayState> = {}, locale: "en" | "tr" = "en") {
  return renderToStaticMarkup(
    <I18nProvider initialPreference={locale} systemLanguages={[locale]}>
      <HelpRelaySwitchView
        state={{ value: true, requested: null, failed: false, ...state }}
        onChange={() => {}}
      />
    </I18nProvider>,
  );
}

describe("HelpRelaySwitchView", () => {
  it("is a switch named Help relay calls and streams, described by what it does", () => {
    const html = render();
    expect(byRole(html, "switch", "Help relay calls and streams")).not.toBeNull();
    expect(textContent(parseMarkup(html))).toContain("pass calls and streams on to others");
  });

  it("is on by default and shows the setting it is given", () => {
    expect(isChecked(render({ value: true }), "Help relay calls and streams")).toBe(true);
    expect(isChecked(render({ value: false }), "Help relay calls and streams")).toBe(false);
  });

  it("is held until the setting is read: on, and disabled", () => {
    const held = byRole(render({ value: null }), "switch", "Help relay calls and streams");
    expect(held !== null && "disabled" in held.attrs).toBe(true);
    expect(isChecked(render({ value: null }), "Help relay calls and streams")).toBe(true);
    const ready = byRole(render(), "switch", "Help relay calls and streams");
    expect(ready !== null && "disabled" in ready.attrs).toBe(false);
  });

  it("shows the change that is under way, and holds the switch while it runs", () => {
    const html = render({ value: true, requested: false });
    expect(isChecked(html, "Help relay calls and streams")).toBe(false);
    expect(byRole(html, "switch", "Help relay calls and streams")?.attrs["aria-busy"]).toBe("true");
  });

  it("says a refused change could not be saved", () => {
    expect(byRole(render({ failed: true }), "alert")).not.toBeNull();
    expect(textContent(parseMarkup(render({ failed: true })))).toContain(
      "That setting couldn't be saved.",
    );
    expect(byRole(render(), "alert")).toBeNull();
  });

  it("is written in Turkish when the app is", () => {
    const html = render({}, "tr");
    const name =
      "G\u00f6r\u00fc\u015fmelerin ve yay\u0131nlar\u0131n aktar\u0131lmas\u0131na yard\u0131m et";
    expect(byRole(html, "switch", name)).not.toBeNull();
  });
});
