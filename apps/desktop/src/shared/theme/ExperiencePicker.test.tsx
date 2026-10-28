import type { ReactNode } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";

import { I18nProvider } from "../../i18n/I18nProvider";
import type { Locale } from "../../i18n/types";
import type { PickerChoice } from "../../state/appearance/appearanceSchema";
import {
  accessibleNameOf,
  byRole,
  countRole,
  describedBy,
  isChecked,
  parseMarkup,
  textContent,
  type MarkupNode,
} from "../../test/markup";
import { cardOfTarget, ExperiencePicker, ExperiencePickerView } from "./ExperiencePicker";
import { derivePickerView, type PickerVariant } from "./experiencePickerModel";
import type { ExperienceId } from "./experiences";

function render(node: ReactNode, locale: Locale = "en"): string {
  return renderToStaticMarkup(
    <I18nProvider initialPreference={locale} systemLanguages={[locale]}>
      <span id="picker-title">Pick your experience</span>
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

/** The accessible names of the card radios, in document order. */
function cardNames(html: string): string[] {
  const root = parseMarkup(html);
  const names: string[] = [];
  const walk = (node: MarkupNode) => {
    if (node.tag === "input" && node.attrs["data-scope"] === "choice-cards") {
      names.push(accessibleNameOf(node, root) ?? "");
    }
    node.children.forEach(walk);
  };
  walk(root);
  return names;
}

/** The markup of the card item whose radio has this value. */
function cardItem(html: string, experience: ExperienceId): string {
  const match = new RegExp(
    `<label data-scope="choice-cards" data-part="item"[^>]*><input[^>]*value="${experience}"[\\s\\S]*?</label>`,
  ).exec(html);
  expect(match, experience).not.toBeNull();
  return match![0];
}

/** Anatomy nodes in document order, including the root if it matches. */
function parts(node: MarkupNode, part: string): MarkupNode[] {
  return [
    ...(node.attrs["data-part"] === part ? [node] : []),
    ...node.children.flatMap((child) => parts(child, part)),
  ];
}

function onePart(node: MarkupNode, part: string): MarkupNode {
  const matches = parts(node, part);
  expect(matches, part).toHaveLength(1);
  return matches[0];
}

const D5: PickerChoice = {
  selection: { kind: "auto", day: "sky-light", night: "night-dark" },
  schemePreference: "system",
};
const RELAY: PickerChoice = { selection: { kind: "fixed", look: "relay-dark" }, schemePreference: "dark" };
const LENS_LIGHT: PickerChoice = { selection: { kind: "fixed", look: "lens-light" }, schemePreference: "light" };

const TWO = "Light \u00b7 Dark";
const DARK = "Always dark";

describe("ExperiencePickerView", () => {
  it.each(["en", "tr"] as const)("names Threshold in %s with the correct language and miniature", locale => {
    const picked: PickerChoice = { selection: { kind: "fixed", look: "terminal-dark" }, schemePreference: "light" };
    const html = view(picked, "settings", { locale });
    const card = cardItem(html, "terminal");
    const name = onePart(parseMarkup(card), "name");
    expect(textContent(name)).toBe(locale === "tr" ? "Eşik" : "Threshold");
    expect(name.attrs.lang).toBe(locale);
    expect(isChecked(html, locale === "tr" ? "Eşik Hep koyu" : "Threshold Always dark")).toBe(true);
    expect(card).toContain('data-scope="preview-art"');
    expect(card).toContain('data-look="terminal-dark"');
  });

  it("renders seven ChoiceCards in a group named by the caller, the framed one checked", () => {
    const html = view(LENS_LIGHT, "settings");
    const group = byRole(html, "group", "Pick your experience")!;
    expect(group.tag).toBe("fieldset");
    expect(group.attrs).toMatchObject({
      "data-scope": "choice-cards", "data-part": "root", "aria-labelledby": "picker-title",
    });
    expect(group.attrs.class.split(/\s+/)).toEqual([
      "hub-choice-cards", "hub-has-scope", "hub-scope-choice-cards", "hub-has-part", "hub-part-root",
    ]);
    expect(html).not.toContain("<legend");
    expect(html.match(/aria-labelledby="picker-title"/g)).toHaveLength(1);
    expect(html.match(/data-scope="choice-cards" data-part="item"/g)).toHaveLength(7);
    expect(isChecked(html, `Aperture ${TWO}`)).toBe(true);
    expect(isChecked(html, `Open Sky ${TWO}`)).toBe(false);
    for (const name of ["Open Sky", "Night Transit", "Aperture", "Horizon", "Pixel City", "Relay", "Threshold"]) {
      const label = parts(parseMarkup(html), "name").find((node) => textContent(node) === name)!;
      expect(label.tag).toBe("span");
      expect(label.attrs.lang).toBe("en");
    }
    expect(html).not.toContain("Recommended");
  });

  it("previews each card in the look a click would select, inside the card's preview slot", () => {
    const html = view(LENS_LIGHT, "settings");
    const skySlot = onePart(parseMarkup(cardItem(html, "sky")), "item-preview");
    expect(skySlot.attrs["aria-hidden"]).toBe("true");
    const skyPreview = skySlot.children.filter((node) => node.tag !== "#text")[0];
    expect(skyPreview.tag).toBe("span");
    expect(skyPreview.attrs["data-hub-preview"]).toBe("");
    expect(skyPreview.attrs.class.split(/\s+/)).toEqual([
      "hub-look-sky-light", "hub-has-part", "hub-part-preview",
    ]);
    const nightPreview = onePart(parseMarkup(cardItem(html, "night")), "preview");
    expect(nightPreview.attrs["data-hub-preview"]).toBe("");
    expect(nightPreview.attrs.class.split(/\s+/)).toEqual([
      "hub-look-night-dark", "hub-has-part", "hub-part-preview",
    ]);
    const pixelPreview = onePart(parseMarkup(cardItem(html, "pixel")), "preview");
    expect(pixelPreview.attrs["data-hub-preview"]).toBe("");
    expect(pixelPreview.attrs.class.split(/\s+/)).toEqual([
      "hub-look-pixel-light", "hub-has-part", "hub-part-preview",
    ]);
    expect(cardItem(html, "pixel")).toContain('data-scope="preview-art"');
    expect(cardItem(html, "pixel")).toContain('data-scope="experience-picker" data-part="accent"');
  });

  it("shows the scheme tags and the scheme choice of a two-scheme look", () => {
    const html = view(LENS_LIGHT, "onboarding");
    expect(html).toContain(TWO);
    expect(html).toContain(DARK);
    const segmented = byRole(html, "radiogroup", "Light or dark");
    expect(segmented?.attrs["data-scope"]).toBe("segmented");
    expect(isChecked(html, "Light")).toBe(true);
    expect(isChecked(html, "Match Windows")).toBe(false);
    expect(html).toContain('data-kind="choice"');
  });

  it("shows Always dark as text for a dark-only experience", () => {
    const html = view(RELAY, "onboarding");
    expect(html).toContain('data-kind="alwaysDark"');
    // The control keeps its reserved place, hidden and inert; the note shows.
    const group = onePart(parseMarkup(html), "scheme-group");
    expect(group.attrs["data-hidden"]).toBe("");
    expect(group.attrs.inert).toBe("");
    const control = group.children.filter((node) => node.tag !== "#text")[0];
    expect(control.tag).toBe("div");
    expect(control.attrs.class.split(/\s+/)).toEqual([
      "hub-segmented", "hub-has-scope", "hub-scope-segmented", "hub-has-part", "hub-part-root",
    ]);
    expect(html).toMatch(/data-part="scheme-note"[^>]*>Always dark</);
    expect(html).not.toMatch(/data-part="scheme-note"[^>]*data-hidden/);
  });

  it("D9: the scheme row reserves one cell for the control and the note", () => {
    const html = view(LENS_LIGHT, "onboarding");
    const slot = onePart(parseMarkup(html), "scheme-slot");
    const cells = slot.children.filter((node) => node.tag !== "#text");
    expect(cells.map((node) => node.attrs["data-part"])).toEqual(["scheme-group", "scheme-note"]);
    expect(cells[0].tag).toBe("div");
    const control = cells[0].children.filter((node) => node.tag !== "#text")[0];
    expect(control.tag).toBe("div");
    expect(control.attrs.class.split(/\s+/)).toEqual([
      "hub-segmented", "hub-has-scope", "hub-scope-segmented", "hub-has-part", "hub-part-root",
    ]);
    expect(cells[1].attrs).toMatchObject({ "data-type": "caption", "data-truncate": "", "data-hidden": "" });
  });

  it("D7: a card is named by its name, scheme tag and tags, and described by its description", () => {
    const html = view(D5, "onboarding");
    expect(cardNames(html)).toEqual([
      `Open Sky ${TWO} Light mode`,
      `Night Transit ${DARK} Dark mode`,
      `Aperture ${TWO}`,
      `Horizon ${DARK}`,
      `Pixel City ${TWO}`,
      `Relay ${DARK}`,
      `Threshold ${DARK}`,
    ]);
    expect(describedBy(html, "radio", `Open Sky ${TWO} Light mode`)).toBe(
      "Daylight cities through round windows.",
    );
  });

  it("D7: both tags on one card follow the name as separate words, in the one tag slot", () => {
    const pairing: PickerChoice = {
      selection: { kind: "auto", day: "sky-light", night: "sky-dark" },
      schemePreference: "system",
    };
    const html = view(pairing, "settings", { latched: true });
    // The look on screen now (light mode in this test) is tagged too, in Settings (#29).
    expect(cardNames(html)[0]).toBe(`Open Sky ${TWO} Light mode Dark mode Now`);
    const tag = onePart(parseMarkup(cardItem(html, "sky")), "item-tag");
    expect(tag.tag).toBe("span");
    expect(tag.children.map((node) => [node.tag, node.attrs["data-part"], textContent(node)])).toEqual([
      ["span", "item-tag-text", "Light mode"], ["span", "item-tag-text", "Dark mode"], ["span", "item-tag-text", "Now"],
    ]);
    expect(onePart(parseMarkup(cardItem(html, "night")), "item-tag").children).toHaveLength(0);
  });

  it("D14: a derived look keeps the experience name in English and its variant in the UI language", () => {
    const pairing: PickerChoice = {
      selection: { kind: "auto", day: "lens-light", night: "sky-dark" },
      schemePreference: "light",
    };
    const html = view(pairing, "settings", { locale: "tr", latched: true });
    const night = byRole(html, "combobox", "Koyu modda");
    expect(night).not.toBeNull();
    // The name keeps lang="en" inside the trigger; the separator and the variant follow it.
    expect(html).toMatch(/data-part="value"[^>]*><span lang="en">Open Sky<\/span> . Alacakaranl/);
    expect(textContent(night!)).toBe("Open Sky \u00b7 Alacakaranl\u0131k");
  });

  it("onboarding's D5 default: Day and Night tags and the pairing line", () => {
    const html = view(D5, "onboarding");
    expect(isChecked(html, `Open Sky ${TWO} Light mode`)).toBe(true);
    expect(onePart(parseMarkup(cardItem(html, "sky")), "item-tag").children.map(textContent)).toEqual(["Light mode"]);
    expect(onePart(parseMarkup(cardItem(html, "night")), "item-tag").children.map(textContent)).toEqual(["Dark mode"]);
    expect(html).toContain("Open Sky in light mode, Night Transit in dark mode");
    expect(countRole(html, "switch")).toBe(0);
  });

  it("Settings: the day-and-night switch, closed and inert while off", () => {
    const html = view(LENS_LIGHT, "settings");
    const toggle = byRole(html, "switch", "Different look in dark mode");
    expect(toggle?.attrs["data-scope"]).toBe("switch");
    expect(isChecked(html, "Different look in dark mode")).toBe(false);
    expect(describedBy(html, "switch", "Different look in dark mode")).toBeUndefined();
    expect(html).toMatch(/data-part="day-night-body" data-state="closed" inert=""/);
  });

  it("Settings: day and night on opens the two look selects with the pairing selected", () => {
    const pairing: PickerChoice = {
      selection: { kind: "auto", day: "lens-light", night: "relay-dark" },
      schemePreference: "light",
    };
    const html = view(pairing, "settings");
    expect(isChecked(html, "Different look in dark mode")).toBe(true);
    expect(html).toMatch(/data-part="day-night-body" data-state="open"/);
    // The row names which look shows when without a second explanatory caption.
    expect(html).toContain("Aperture in light mode, Relay in dark mode");
    expect(textContent(byRole(html, "combobox", "In light mode")!)).toBe("Aperture");
    expect(textContent(byRole(html, "combobox", "In dark mode")!)).toBe("Relay");
    // The committed option's swatch shows in the trigger.
    const swatches = parts(parseMarkup(html), "root").filter((node) => node.attrs["data-scope"] === "look-swatch");
    expect(swatches.map((node) => node.attrs["data-hub-preview"])).toEqual(["", ""]);
    expect(swatches.map((node) => node.attrs.class.split(/\s+/))).toEqual([
      ["hub-look-lens-light", "hub-has-scope", "hub-scope-look-swatch", "hub-has-part", "hub-part-root"],
      ["hub-look-relay-dark", "hub-has-scope", "hub-scope-look-swatch", "hub-has-part", "hub-part-root"],
    ]);
  });

  it("the busy card waits 300 ms before it shows (nothing in the first render)", () => {
    const html = view(RELAY, "onboarding", { busy: "relay" });
    expect(cardItem(html, "relay")).not.toContain("data-busy");
    expect(cardItem(html, "relay")).not.toContain('data-scope="spinner"');
  });

  it("renders in Turkish with untranslated experience names", () => {
    const html = view(D5, "onboarding", { locale: "tr" });
    const name = onePart(parseMarkup(cardItem(html, "sky")), "name");
    expect(name.attrs.lang).toBe("en");
    expect(textContent(name)).toBe("Open Sky");
    expect(onePart(parseMarkup(cardItem(html, "sky")), "item-tag").children.map(textContent)).toEqual(["A\u00e7\u0131k mod"]);
    expect(onePart(parseMarkup(cardItem(html, "night")), "item-tag").children.map(textContent)).toEqual(["Koyu mod"]);
    expect(html).toContain("A\u00e7\u0131k modda Open Sky, koyu modda Night Transit");
    expect(html).toContain("A\u00e7\u0131k \u00b7 Koyu");
    expect(html).toContain("Hep koyu");
  });

  it("Settings in Turkish", () => {
    const html = view(LENS_LIGHT, "settings", { locale: "tr" });
    expect(html).toContain("Koyu modda farkl\u0131 tema");
    expect(html).toContain("Windows&#x27;a uy");
  });
});

describe("ExperiencePicker", () => {
  it("connects to the device document: a first run shows Open Sky in Match Windows", () => {
    const html = render(<ExperiencePicker variant="onboarding" labelledBy="picker-title" />);
    expect(isChecked(html, `Open Sky ${TWO}`)).toBe(true);
    expect(html).not.toContain("in dark mode");
  });
});

describe("cardOfTarget", () => {
  const CARD_ITEM = '[data-scope="choice-cards"][data-part="item"]';

  /** An element-like target: `closest` finds a card item holding an input of this value. */
  function target(inputValue: string | null): EventTarget {
    const item = { matches: (selector: string) => selector === CARD_ITEM, querySelector: () => ({ value: inputValue }) };
    return { closest: (selector: string) => (inputValue !== null && selector === CARD_ITEM ? item : null) } as never;
  }

  it("names the experience of the card the pointer or the keyboard focus sits in", () => {
    expect(cardOfTarget(target("horizon"))).toBe("horizon");
    expect(cardOfTarget(target("pixel"))).toBe("pixel");
  });

  it("names none outside the cards, for a value that is no experience, and without a target", () => {
    expect(cardOfTarget(target(null))).toBeNull();
    expect(cardOfTarget(target("not-an-experience"))).toBeNull();
    expect(cardOfTarget(null)).toBeNull();
    expect(cardOfTarget({} as EventTarget)).toBeNull();
  });
});
