import type { ReactNode } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { afterEach, describe, expect, it } from "vitest";

import { I18nProvider } from "../../../i18n/I18nProvider";
import type { Locale } from "../../../i18n/types";
import { HubCombobox, foldForMatch, matchRange } from "../primitive/HubCombobox";
import { HubPopover } from "../primitive/HubPopover";
import { HubTooltip } from "../primitive/HubTooltip";
import { ConfirmHost } from "./ConfirmHost";
import { HubDialog, dialogReturnsFocus } from "./HubDialog";
import { HubHoverCard } from "./HubHoverCard";
import { HubScrollArea, thumbGeometry } from "./HubScrollArea";
import { HubSelect, type SelectOption } from "./HubSelect";
import { HubSheet } from "./HubSheet";
import { EMPTY_TYPEAHEAD, typeaheadStep } from "./selectModel";
import { confirmQueue } from "./useConfirm";

function inLocale(locale: Locale, node: ReactNode): string {
  return renderToStaticMarkup(
    <I18nProvider initialPreference={locale} systemLanguages={[locale]}>
      {node}
    </I18nProvider>,
  );
}

const looks: SelectOption[] = [
  { value: "sky-light", label: "Open Sky", group: "By day", leading: <span data-swatch="" /> },
  { value: "lens-light", label: "Aperture", group: "By day", disabled: true },
  { value: "night-dark", label: "Night Transit", group: "At night", description: "Neon over a sleeping city" },
];

describe("HubSelect", () => {
  it("renders a closed select-only combobox that never shows its list", () => {
    const html = renderToStaticMarkup(
      <HubSelect label="Look" value="night-dark" onValueChange={() => undefined} options={looks} placeholder="Pick" />,
    );
    expect(html).toMatch(/<button[^>]*role="combobox"[^>]*aria-haspopup="listbox"[^>]*aria-expanded="false"/);
    expect(html).toContain('data-part="value"');
    expect(html).toContain("Night Transit");
    expect(html).not.toContain('role="listbox"');
  });

  it("lists grouped options with values, marking only the committed one selected", () => {
    const html = renderToStaticMarkup(
      <HubSelect
        label="Look"
        value="night-dark"
        onValueChange={() => undefined}
        options={looks}
        placeholder="Pick"
        portal={false}
        defaultOpen
      />,
    );
    expect(html).toContain('role="listbox"');
    expect(html.match(/role="group"/g)).toHaveLength(2);
    expect(html).toContain('data-part="group-label"');
    expect(html.match(/aria-selected="true"/g)).toHaveLength(1);
    expect(html).toContain('data-value="night-dark" aria-selected="true"');
    expect(html).toContain('data-value="lens-light" aria-selected="false" aria-disabled="true"');
    expect(html).toContain('data-part="item-description"');
    expect(html).toContain("data-swatch");
  });

  it("keeps a stale value on the trigger with its warning", () => {
    const html = renderToStaticMarkup(
      <HubSelect
        label="Microphone"
        value="usb-mic"
        onValueChange={() => undefined}
        options={[]}
        placeholder="Pick"
        stale={{ label: "USB microphone", description: "Not connected" }}
      />,
    );
    expect(html).toMatch(/role="combobox"[^>]*data-stale=""/);
    expect(html).toContain("USB microphone");
    expect(html).toContain("Not connected");
    expect(html).not.toMatch(/data-part="value"[^>]*data-placeholder/);
  });

  it("renders a label node with a part in another language, named and matched by its label", () => {
    const dusk: SelectOption = {
      value: "sky-dark",
      label: "Open Sky \u00b7 Alacakaranl\u0131k",
      labelNode: (
        <>
          <span lang="en">Open Sky</span>{" \u00b7 Alacakaranl\u0131k"}
        </>
      ),
    };
    const options = [looks[0]!, dusk, looks[2]!];
    const html = renderToStaticMarkup(
      <HubSelect label="Look" value="sky-dark" onValueChange={() => undefined} options={options} placeholder="Pick" portal={false} defaultOpen />,
    );
    // The trigger and the list render the marked-up node.
    expect(html.match(/<span lang="en">Open Sky<\/span>/g)).toHaveLength(2);
    // The rendered text, which names the option, is the label.
    const textOf = (match: RegExpMatchArray | null) => (match?.[1] ?? "").replace(/<[^>]+>/g, "");
    expect(textOf(html.match(/data-value="sky-dark"[^>]*>.*?data-part="item-label"[^>]*>(.*?)<\/span><\/span>/))).toBe(
      dusk.label,
    );
    expect(textOf(html.match(/data-part="value"[^>]*>(.*?)<\/span><span data-scope="select" data-part="indicator"/))).toBe(
      dusk.label,
    );
    // Typeahead matches the label from its start, across the marked-up part.
    const collator = new Intl.Collator("tr", { sensitivity: "base" });
    expect(typeaheadStep(options, EMPTY_TYPEAHEAD, "a", 1_000, -1, collator).index).toBe(-1);
    let step = { index: -1, typeahead: EMPTY_TYPEAHEAD };
    for (const char of "open sky \u00b7") step = typeaheadStep(options, step.typeahead, char, 1_000, step.index, collator);
    expect(step.index).toBe(1);
  });

  it("reserves three skeleton rows while loading and names an empty list", () => {
    const loading = renderToStaticMarkup(
      <HubSelect label="L" value={null} onValueChange={() => undefined} options={[]} placeholder="Pick" loading loadingLabel="Loading" portal={false} defaultOpen />,
    );
    expect(loading.match(/data-part="skeleton"/g)).toHaveLength(3);
    const empty = renderToStaticMarkup(
      <HubSelect label="L" value={null} onValueChange={() => undefined} options={[]} placeholder="Pick" emptyLabel="No options" portal={false} defaultOpen />,
    );
    expect(empty).toMatch(/data-part="empty"[^>]*>No options</);
  });
});

describe("HubDialog", () => {
  it("renders the anatomy with a labelled title and a reserved feedback slot", () => {
    const html = renderToStaticMarkup(
      <HubDialog
        open
        onClose={() => undefined}
        title="Rename group"
        description="Only you see this name."
        closeLabel="Close"
        feedback={null}
        footer={<span>actions</span>}
        portal={false}
      >
        body
      </HubDialog>,
    );
    expect(html).toMatch(/role="dialog"[^>]*aria-labelledby="([^"]+)"[^>]*aria-describedby="([^"]+)"/);
    for (const part of ["header", "title", "description", "close", "body", "feedback", "footer"]) {
      expect(html).toContain(`data-scope="dialog" data-part="${part}"`);
    }
    expect(html).toContain('aria-label="Close"');
  });

  it("renders nothing while closed", () => {
    expect(
      renderToStaticMarkup(<HubDialog open={false} onClose={() => undefined} title="T" closeLabel="Close" portal={false} />),
    ).toBe("");
  });
});

describe("ConfirmHost", () => {
  afterEach(() => confirmQueue.drain());

  it.each(["en", "tr"] as const)("shows the head request as an alert dialog (%s)", (locale) => {
    void confirmQueue.enqueue({
      title: "Delete this message?",
      description: "It disappears for everyone.",
      confirmLabel: "Delete message",
      tone: "danger",
      typeToConfirm: { expected: "general", prompt: "Type the channel name" },
    });
    const html = inLocale(locale, <ConfirmHost portal={false} />);
    expect(html).toMatch(/role="alertdialog"/);
    expect(html).toContain('data-tone="danger"');
    expect(html).toContain("Delete message");
    expect(html).toContain(locale === "en" ? ">Cancel<" : ">\u0130ptal<");
    expect(html).toContain("Type the channel name");
    expect(html).toContain('data-scope="text-field"');
    expect(html).toMatch(/data-least-destructive=""/);
  });
});

describe("HubSheet", () => {
  it("docks as a complementary region with a resize separator", () => {
    const html = renderToStaticMarkup(
      <HubSheet presentation="docked" open onClose={() => undefined} title="Members" closeLabel="Close" resizable resizeLabel="Resize panel" id="members">
        list
      </HubSheet>,
    );
    expect(html).toMatch(/role="complementary"[^>]*aria-labelledby=/);
    expect(html).toContain('data-presentation="docked"');
    expect(html).toMatch(/role="separator" aria-orientation="vertical" aria-label="Resize panel" aria-valuenow="\d+"/);
    expect(html).toContain('data-part="body"');
  });
});

describe("dialog focus return", () => {
  it("returns focus by default and asks a function when the exit has played", () => {
    let moved = false;
    const returnFocus = () => !moved;
    expect(dialogReturnsFocus(undefined)).toBe(true);
    expect(dialogReturnsFocus(true)).toBe(true);
    expect(dialogReturnsFocus(false)).toBe(false);
    expect(dialogReturnsFocus(returnFocus)).toBe(true);
    moved = true;
    expect(dialogReturnsFocus(returnFocus)).toBe(false);
  });
});

describe("floating specimens", () => {
  it("renders a label tooltip hidden from assistive technology with its shortcut", () => {
    const html = renderToStaticMarkup(
      <HubTooltip content="Search" shortcut={["Ctrl", "K"]} portal={false} defaultOpen>
        <button type="button" aria-label="Search" />
      </HubTooltip>,
    );
    expect(html).toMatch(/role="tooltip" aria-hidden="true"/);
    expect(html).toContain('data-scope="kbd"');
  });

  it("keeps the anchor and never opens while disabled", () => {
    const anchor = <button type="button" aria-label="Online" />;
    const enabled = renderToStaticMarkup(
      <HubTooltip content="Online" portal={false} defaultOpen>
        {anchor}
      </HubTooltip>,
    );
    const disabled = renderToStaticMarkup(
      <HubTooltip content="Online" portal={false} defaultOpen disabled>
        {anchor}
      </HubTooltip>,
    );
    expect(enabled).toContain('role="tooltip"');
    expect(disabled).not.toContain('role="tooltip"');
    expect(disabled).toBe(renderToStaticMarkup(anchor));
  });

  it("renders a popover and a hover card as non-modal dialogs", () => {
    const popover = renderToStaticMarkup(
      <HubPopover
        label="Invite"
        title="Invite people"
        closeLabel="Close"
        trigger={{ render: (props) => <button {...props}>Invite</button> }}
        renderContent={() => <p>Link</p>}
        portal={false}
        defaultOpen
      />,
    );
    expect(popover).toMatch(/aria-haspopup="dialog" aria-expanded="true"/);
    expect(popover).toMatch(/role="dialog"[^>]*aria-labelledby/);
    expect(popover).not.toContain("aria-modal");
    const card = renderToStaticMarkup(
      <HubHoverCard label="Aiko" content={<p>Online</p>} portal={false} defaultOpen>
        <button type="button">Aiko</button>
      </HubHoverCard>,
    );
    expect(card).toMatch(/role="dialog" aria-label="Aiko"/);
  });
});

describe("combobox matching", () => {
  it("folds case, marks and the dotless i", () => {
    expect(foldForMatch("\u0130stanbul").folded).toBe("istanbul");
    expect(foldForMatch("Kad\u0131k\u00f6y").folded).toBe("kadikoy");
    expect(matchRange("Be\u015fikta\u015f \u0130skelesi", "iske")).toEqual([9, 13]);
    expect(matchRange("Moda", "x")).toBeNull();
  });

  it("renders the input as a combobox with its list closed", () => {
    const html = renderToStaticMarkup(<HubCombobox options={["Away"]} triggerLabel="Status options" defaultValue="Away" />);
    expect(html).toMatch(/role="combobox"[^>]*aria-autocomplete="list"[^>]*aria-expanded="false"/);
    expect(html).toContain('aria-label="Status options"');
  });

  it("mirrors an invalid value into its input's data-invalid for the skins", () => {
    const valid = renderToStaticMarkup(<HubCombobox options={["Away"]} triggerLabel="Status options" />);
    const invalid = renderToStaticMarkup(
      <HubCombobox options={["Away"]} triggerLabel="Status options" aria-invalid />,
    );
    expect(valid).not.toContain("data-invalid");
    expect(invalid).toMatch(/role="combobox"[^>]*data-invalid=""/);
  });
});

describe("scroll areas", () => {
  it("sizes the Tier B thumb from the viewport and hides it without overflow", () => {
    expect(thumbGeometry(200, 800, 200)).toEqual({ size: 50, travel: 150, visible: true });
    expect(thumbGeometry(200, 20_000, 200)).toEqual({ size: 24, travel: 176, visible: true });
    expect(thumbGeometry(200, 200, 200).visible).toBe(false);
  });

  it("makes a viewport with nothing focusable a named tab stop and draws Tier B parts", () => {
    const html = renderToStaticMarkup(
      <HubScrollArea tier="b" label="Participants">
        <p>Aiko</p>
      </HubScrollArea>,
    );
    expect(html).toMatch(/data-part="viewport" tabindex="0" role="region" aria-label="Participants"/);
    expect(html).toContain('data-part="scrollbar"');
    expect(html).toContain('data-part="thumb"');
  });
});
