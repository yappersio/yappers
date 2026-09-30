import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";

import { I18nProvider } from "../../i18n/I18nProvider";
import { byRole, isChecked, parseMarkup, textContent } from "../../test/markup";

import { ScopedVoiceNoiseSuppressionSwitch } from "./ScopedVoiceNoiseSuppression";

function render(
  props: { enabled?: boolean; disabled?: boolean; busy?: boolean } = {},
  locale: "en" | "tr" = "en",
) {
  return renderToStaticMarkup(
    <I18nProvider initialPreference={locale} systemLanguages={[locale]}>
      <ScopedVoiceNoiseSuppressionSwitch
        enabled={props.enabled ?? true}
        disabled={props.disabled ?? false}
        busy={props.busy ?? false}
        onChange={() => {}}
      />
    </I18nProvider>,
  );
}

describe("ScopedVoiceNoiseSuppressionSwitch", () => {
  it("is a switch named for the AI noise suppression, described by what it does", () => {
    const html = render();
    expect(byRole(html, "switch", "AI noise suppression")).not.toBeNull();
    expect(textContent(parseMarkup(html))).toContain("background noise");
  });

  it("shows the setting it is given", () => {
    expect(isChecked(render({ enabled: true }), "AI noise suppression")).toBe(true);
    expect(isChecked(render({ enabled: false }), "AI noise suppression")).toBe(false);
  });

  it("can be held, and shows a command running", () => {
    const held = byRole(render({ disabled: true }), "switch", "AI noise suppression");
    expect(held !== null && "disabled" in held.attrs).toBe(true);
    const running = byRole(render({ busy: true }), "switch", "AI noise suppression");
    expect(running?.attrs["aria-busy"]).toBe("true");
    const idle = byRole(render(), "switch", "AI noise suppression");
    expect(idle !== null && "disabled" in idle.attrs).toBe(false);
  });

  it("is written in Turkish when the app is", () => {
    const name = "Yapay zek\u00e2 g\u00fcr\u00fclt\u00fc engelleme";
    expect(byRole(render({}, "tr"), "switch", name)).not.toBeNull();
  });
});
