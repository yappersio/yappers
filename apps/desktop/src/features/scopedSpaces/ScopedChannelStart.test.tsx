import type { ReactElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";

import { I18nProvider } from "../../i18n/I18nProvider";
import { defaultSpacePlace } from "../../state/appearance/spaceArtStore";
import { parseMarkup, textContent, type MarkupNode } from "../../test/markup";
import { ScopedChannelStart } from "./ScopedChannelStart";

function render(element: ReactElement, locale: "en" | "tr" = "en") {
  return parseMarkup(
    renderToStaticMarkup(
      <I18nProvider initialPreference={locale} systemLanguages={[locale]}>
        {element}
      </I18nProvider>,
    ),
  );
}

function findAll(root: MarkupNode, attrs: Record<string, string>): MarkupNode[] {
  const found: MarkupNode[] = [];
  const visit = (node: MarkupNode) => {
    if (Object.entries(attrs).every(([name, value]) => node.attrs[name] === value)) found.push(node);
    node.children.forEach(visit);
  };
  visit(root);
  return found;
}

const props = {
  channel: { id: "c1", name: "genel" },
  space: { id: "s1", name: "Tokyo Crew" },
  place: defaultSpacePlace("s1"),
};

describe("ScopedChannelStart (THEME2's compact channel start)", () => {
  it("welcomes to the channel in the document's language, the name in its own", () => {
    const en = render(<ScopedChannelStart {...props} />);
    const title = findAll(en, { "data-scope": "space-channel", "data-part": "start-title" })[0];
    expect(textContent(title)).toBe("Welcome to #genel");
    const tr = render(<ScopedChannelStart {...props} />, "tr");
    const trTitle = findAll(tr, { "data-scope": "space-channel", "data-part": "start-title" })[0];
    expect(textContent(trTitle)).toBe("#genel kanalına hoş geldin");
    // User text never forces English: a name without Turkish letters inherits the document's.
    const name = trTitle.children.find((child) => child.tag === "span");
    expect(name?.attrs.lang).toBeUndefined();
  });

  it("says, on one line, that this is the start and that history is end-to-end encrypted on members' devices", () => {
    const root = render(<ScopedChannelStart {...props} />);
    const line = findAll(root, { "data-scope": "space-channel", "data-part": "start-line" })[0];
    expect(textContent(line)).toBe(
      "This is the start of the channel.End-to-end encrypted; history lives on members' devices.",
    );
    expect(textContent(line)).not.toMatch(/server/i);
  });

  it("keeps the look's mark decorative", () => {
    const root = render(<ScopedChannelStart {...props} />);
    const mark = findAll(root, { "data-scope": "space-channel", "data-part": "start-mark" })[0];
    const decor = findAll(mark, { "data-scope": "channel-start", "data-part": "root" })[0];
    expect(decor.attrs["aria-hidden"]).toBe("true");
  });
});
