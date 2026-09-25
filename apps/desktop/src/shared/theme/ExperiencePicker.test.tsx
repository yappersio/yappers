import type { ReactNode } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";

import { I18nProvider } from "../../i18n/I18nProvider";
import type { Locale } from "../../i18n/types";
import type { PickerChoice } from "../../state/appearance/appearanceSchema";
import { ExperiencePicker, ExperiencePickerView } from "./ExperiencePicker";
import { derivePickerView, type PickerVariant } from "./experiencePickerModel";
import type { ExperienceId } from "./experiences";

function render(node: ReactNode, locale: Locale = "en"): string {
  return renderToStaticMarkup(
    <I18nProvider initialPreference={locale} systemLanguages={[locale]}>
      {node}
    </I18nProvider>,
  );
}

function view(
  choice: PickerChoice,
  variant: PickerVariant,
  options: { busy?: ExperienceId; latched?: boolean; locale?: Locale } = {},
): string {
  return render(
    <ExperiencePickerView
      variant={variant}
      labelledBy="picker-title"
      view={derivePickerView(choice, false, { variant, dayNightLatched: options.latched ?? false })}
      busy={options.busy ?? null}
      onInput={() => undefined}
    />,
    options.locale,
  );
}

/** The opening tag of the card of one experience. */
function card(html: string, experience: ExperienceId): string {
  const match = new RegExp(`<div role="radio"[^>]*data-experience="${experience}"[^>]*>`).exec(html);
  expect(match, experience).not.toBeNull();
  return match![0];
}

const D5: PickerChoice = {
  selection: { kind: "auto", day: "sky-light", night: "night-dark" },
  schemePreference: "system",
};
const RELAY: PickerChoice = { selection: { kind: "fixed", look: "relay-dark" }, schemePreference: "dark" };
const LENS_LIGHT: PickerChoice = { selection: { kind: "fixed", look: "lens-light" }, schemePreference: "light" };

describe("ExperiencePickerView", () => {
  it("renders six cards in a labelled radio group, the framed one checked and focusable", () => {
    const html = view(LENS_LIGHT, "settings");
    expect(html).toContain('role="radiogroup" aria-labelledby="picker-title"');
    expect(html.match(/data-part="card"/g)).toHaveLength(6);
    expect(card(html, "lens")).toContain('aria-checked="true"');
    expect(card(html, "lens")).toContain('tabindex="0"');
    expect(card(html, "lens")).toContain("data-selected");
    expect(card(html, "sky")).toContain('aria-checked="false"');
    expect(card(html, "sky")).toContain('tabindex="-1"');
    for (const name of ["Open Sky", "Night Transit", "Aperture", "Horizon", "Pixel City", "Relay"]) {
      expect(html).toContain(`lang="en">${name}</span>`);
    }
    expect(html).not.toContain("Recommended");
  });

  it("previews each card in the look a click would select, inside a hub-look container", () => {
    const html = view(LENS_LIGHT, "settings");
    expect(html).toContain('class="hub-look-sky-light" data-hub-preview=""');
    expect(html).toContain('class="hub-look-night-dark" data-hub-preview=""');
    expect(html).toContain('class="hub-look-pixel-light" data-hub-preview=""');
    expect(html).toContain('data-scope="preview-art"');
  });

  it("shows the scheme tags and the scheme choice of a two-scheme look", () => {
    const html = view(LENS_LIGHT, "onboarding");
    expect(html).toContain("Light \u00b7 Dark");
    expect(html).toContain("Always dark");
    expect(html).toMatch(/role="radio" aria-checked="true"[^>]*data-part="scheme-option"[^>]*>Light</);
    expect(html).toContain('data-kind="choice"');
  });

  it("shows Always dark as text for a dark-only experience", () => {
    const html = view(RELAY, "onboarding");
    expect(html).toContain('data-kind="alwaysDark"');
    // The control keeps its reserved place, hidden and inert; the note shows.
    expect(html).toMatch(/data-part="scheme-group" data-hidden="" inert=""/);
    expect(html).toMatch(/data-part="scheme-note"[^>]*>Always dark</);
    expect(html).not.toMatch(/data-part="scheme-note"[^>]*data-hidden/);
  });

  it("D9: the scheme row reserves one cell for the control and the note", () => {
    const html = view(LENS_LIGHT, "onboarding");
    expect(html).toMatch(/data-part="scheme-slot"><div role="radiogroup"[^>]*data-part="scheme-group">/);
    expect(html).toMatch(/data-part="scheme-note" data-type="caption" data-truncate="" data-hidden=""/);
  });

  it("D7: a card is named by its name, scheme tag and tags, and described by its description", () => {
    const html = view(D5, "onboarding");
    const sky = card(html, "sky");
    const labelledBy = /aria-labelledby="([^"]+)"/.exec(sky)![1].split(" ");
    expect(labelledBy).toHaveLength(3);
    const text = (id: string) => new RegExp(`id="${id}"[^>]*>([^<]+)<`).exec(html)![1];
    expect(labelledBy.map(text)).toEqual(["Open Sky", "Light \u00b7 Dark", "Day"]);
    const describedBy = /aria-describedby="([^"]+)"/.exec(sky)![1];
    expect(text(describedBy)).toBe("Cities in daylight, seen through round windows above the clouds.");
  });

  it("D14: a derived look keeps the experience name in English and its variant in the UI language", () => {
    const pairing: PickerChoice = {
      selection: { kind: "auto", day: "lens-light", night: "sky-dark" },
      schemePreference: "light",
    };
    const html = view(pairing, "settings", { locale: "tr", latched: true });
    expect(html).toContain('<span lang="en">Open Sky</span> \u00b7 Alacakaranl\u0131k');
  });

  it("onboarding's D5 default: Day and Night tags and the pairing line", () => {
    const html = view(D5, "onboarding");
    expect(card(html, "sky")).toContain('aria-checked="true"');
    expect(html).toMatch(/data-tag="day"[^>]*>Day</);
    expect(html).toMatch(/data-tag="night"[^>]*>Night</);
    expect(html).toContain("Open Sky by day, Night Transit at night");
    expect(html).not.toContain('role="switch"');
  });

  it("Settings: the day-and-night switch, closed and inert while off", () => {
    const html = view(LENS_LIGHT, "settings");
    expect(html).toMatch(/role="switch" aria-checked="false"/);
    expect(html).toMatch(/data-part="day-night-body" data-state="closed" inert=""/);
  });

  it("Settings: day and night on opens the two look lists with the pairing checked", () => {
    const pairing: PickerChoice = {
      selection: { kind: "auto", day: "lens-light", night: "relay-dark" },
      schemePreference: "light",
    };
    const html = view(pairing, "settings");
    expect(html).toMatch(/role="switch" aria-checked="true"/);
    expect(html).toMatch(/data-part="day-night-body" data-state="open"/);
    expect(html).toContain("Changes with Windows light and dark mode");
    const checked = [...html.matchAll(/aria-checked="true"[^>]*data-part="look-option"[\s\S]*?lang="en">([^<]+)</g)].map(
      (match) => match[1],
    );
    expect(checked).toEqual(["Aperture", "Relay"]);
    expect(html.match(/data-part="look-option"/g)).toHaveLength(18);
  });

  it("marks the busy card", () => {
    const html = view(RELAY, "onboarding", { busy: "relay" });
    expect(card(html, "relay")).toContain('aria-busy="true"');
    expect(card(html, "relay")).toContain("data-busy");
    expect(card(html, "sky")).not.toContain("data-busy");
  });

  it("renders in Turkish with untranslated experience names", () => {
    const html = view(D5, "onboarding", { locale: "tr" });
    expect(html).toContain('lang="en">Open Sky</span>');
    expect(html).toMatch(/data-tag="day"[^>]*>G\u00fcnd\u00fcz</);
    expect(html).toMatch(/data-tag="night"[^>]*>Gece</);
    expect(html).toContain("G\u00fcnd\u00fcz Open Sky, gece Night Transit");
    expect(html).toContain("A\u00e7\u0131k \u00b7 Koyu");
    expect(html).toContain("Hep koyu");
  });

  it("Settings in Turkish", () => {
    const html = view(LENS_LIGHT, "settings", { locale: "tr" });
    expect(html).toContain("Gece farkl\u0131 bir g\u00f6r\u00fcn\u00fcm kullan");
    expect(html).toContain("Windows&#x27;a uy");
  });
});

describe("ExperiencePicker", () => {
  it("connects to the device document: a first run shows the D5 default", () => {
    const html = render(<ExperiencePicker variant="onboarding" labelledBy="picker-title" />);
    expect(card(html, "sky")).toContain('aria-checked="true"');
    expect(html).toContain("Open Sky by day, Night Transit at night");
  });
});
