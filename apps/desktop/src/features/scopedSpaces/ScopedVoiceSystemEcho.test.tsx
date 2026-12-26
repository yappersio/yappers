import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";

import { I18nProvider } from "../../i18n/I18nProvider";
import { byRole, isChecked, parseMarkup, textContent } from "../../test/markup";

import { ScopedVoiceSystemEchoSwitch } from "./ScopedVoiceSystemEcho";

function render(
  props: { enabled?: boolean; disabled?: boolean; busy?: boolean } = {},
  locale: "en" | "tr" = "en",
) {
  return renderToStaticMarkup(
    <I18nProvider initialPreference={locale} systemLanguages={[locale]}>
      <ScopedVoiceSystemEchoSwitch
        enabled={props.enabled ?? true}
        disabled={props.disabled ?? false}
        busy={props.busy ?? false}
        onChange={() => {}}
      />
    </I18nProvider>,
  );
}

describe("ScopedVoiceSystemEchoSwitch", () => {
  it("is a switch named for other apps' sound, described by what it does", () => {
    const html = render();
    expect(byRole(html, "switch", "Remove other apps' sound")).not.toBeNull();
    expect(textContent(parseMarkup(html))).toContain("macOS asks for permission");
  });

  it("shows the setting it is given", () => {
    expect(isChecked(render({ enabled: true }), "Remove other apps' sound")).toBe(true);
    expect(isChecked(render({ enabled: false }), "Remove other apps' sound")).toBe(false);
  });

  it("can be held, and shows a command running", () => {
    const held = byRole(render({ disabled: true }), "switch", "Remove other apps' sound");
    expect(held !== null && "disabled" in held.attrs).toBe(true);
    const running = byRole(render({ busy: true }), "switch", "Remove other apps' sound");
    expect(running?.attrs["aria-busy"]).toBe("true");
    const idle = byRole(render(), "switch", "Remove other apps' sound");
    expect(idle !== null && "disabled" in idle.attrs).toBe(false);
  });

  it("is written in Turkish when the app is", () => {
    const name = "Diğer uygulamaların sesini temizle";
    expect(byRole(render({}, "tr"), "switch", name)).not.toBeNull();
  });
});
