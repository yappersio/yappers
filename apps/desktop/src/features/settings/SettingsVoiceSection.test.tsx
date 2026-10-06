import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";

import { I18nProvider } from "../../i18n/I18nProvider";
import { byRole } from "../../test/markup";

import { SettingsVoiceSection } from "./SettingsVoiceSection";

function render(locale: "en" | "tr" = "en") {
  return renderToStaticMarkup(
    <I18nProvider initialPreference={locale} systemLanguages={[locale]}>
      <SettingsVoiceSection />
    </I18nProvider>,
  );
}

describe("SettingsVoiceSection", () => {
  it("lists the devices, the AI noise suppression, the microphone test and the keys, in that order", () => {
    const html = render();
    const order = [
      "Input device",
      "AI noise suppression",
      "Microphone test",
      "Input level",
      "Input sensitivity",
      "Hear myself",
      "Keyboard",
    ].map((words) => html.indexOf(words));
    expect(order.every((at) => at >= 0)).toBe(true);
    expect(order).toEqual([...order].sort((a, b) => a - b));
  });

  it("has the AI noise suppression switch, on by default and held until the voice settings are read", () => {
    const html = render();
    const noise = byRole(html, "switch", "AI noise suppression");
    expect(noise).not.toBeNull();
    expect(noise?.attrs.checked).toBeDefined();
    expect(noise !== null && "disabled" in noise.attrs).toBe(true);
  });

  it("has Help relay calls and streams, on by default and held until the setting is read", () => {
    const relay = byRole(render(), "switch", "Help relay calls and streams");
    expect(relay).not.toBeNull();
    expect(relay?.attrs.checked).toBeDefined();
    expect(relay !== null && "disabled" in relay.attrs).toBe(true);
    // It comes after the microphone test and before the keys.
    const html = render();
    expect(html.indexOf("Hear myself")).toBeLessThan(html.indexOf("Help relay calls and streams"));
    expect(html.indexOf("Help relay calls and streams")).toBeLessThan(html.indexOf("Keyboard"));
  });

  it("has the microphone test's meter, sensitivity slider and Hear myself", () => {
    const html = render();
    expect(byRole(html, "meter", "Input level")).not.toBeNull();
    expect(byRole(html, "slider", "Input sensitivity")).not.toBeNull();
    expect(byRole(html, "switch", "Hear myself")).not.toBeNull();
  });

  it("is written in Turkish when the app is", () => {
    const html = render("tr");
    const noise = byRole(html, "switch", "Yapay zek\u00e2 g\u00fcr\u00fclt\u00fc engelleme");
    expect(noise).not.toBeNull();
    expect(byRole(html, "meter", "Giri\u015f d\u00fczeyi")).not.toBeNull();
    expect(byRole(html, "slider", "Giri\u015f duyarl\u0131l\u0131\u011f\u0131")).not.toBeNull();
    expect(byRole(html, "switch", "Kendimi duy")).not.toBeNull();
    expect(html).toContain("Mikrofon testi");
    const relayName =
      "G\u00f6r\u00fc\u015fmelerin ve yay\u0131nlar\u0131n aktar\u0131lmas\u0131na yard\u0131m et";
    expect(byRole(html, "switch", relayName)).not.toBeNull();
  });
});
