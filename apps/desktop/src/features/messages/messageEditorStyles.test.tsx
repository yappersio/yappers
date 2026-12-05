import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it, vi } from "vitest";

import { I18nProvider } from "../../i18n/I18nProvider";
import { DmMessageEditor } from "./DmMessageEditor";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));

const { readFileSync } = await vi.importActual<{ readFileSync(path: URL, encoding: "utf8"): string }>("node:fs");

const CONVERSATION = readFileSync(
  new URL("../../styles/features/messages-conversation.css", import.meta.url),
  "utf8",
);
const COMPONENTS = readFileSync(
  new URL("../../styles/components/composites.css", import.meta.url),
  "utf8",
);
const PRIMITIVES = readFileSync(
  new URL("../../styles/components/primitives.css", import.meta.url),
  "utf8",
);
const RELAY = readFileSync(
  new URL("../../styles/skins/relay-notch.css", import.meta.url),
  "utf8",
);

// The DM edit view (test 0.0.1 #146): the message is marked by its row's tinted band and start
// bar; the field itself adds no second frame, surface or inset around the text.
describe("the DM edit view", () => {
  it("draws a plain-chrome field with the keys, Cancel and Save", () => {
    const html = renderToStaticMarkup(
      createElement(I18nProvider, {
        initialPreference: "en",
        systemLanguages: ["en"],
        children: createElement(DmMessageEditor, {
          peerAccountId: "a".repeat(64),
          deliveryId: "b".repeat(32),
          initial: "Yes! Bringing it Saturday",
          onSaved: () => undefined,
          onDone: () => undefined,
        }),
      }),
    );
    expect(html).toContain('data-chrome="plain"');
    expect(html).toContain("Esc");
    expect(html).toContain("Cancel");
    expect(html).toContain("Enter");
    expect(html).toContain("Save");
  });

  it("starts the field on the message's column with no inset of its own", () => {
    expect(CONVERSATION).toMatch(
      /\.hub-scope-messages-timeline\.hub-part-editor > \.hub-scope-text-area\.hub-part-control \{\s*padding: 0;\s*\}/u,
    );
  });

  it("drops the field surface and frame from a plain-chrome field in every look", () => {
    expect(PRIMITIVES).toMatch(
      /\.hub-scope-text-area\.hub-part-control\[data-chrome="plain"\]::before,\s*\.hub-scope-text-area\.hub-part-control\[data-chrome="plain"\]::after \{\s*content: none;\s*\}/u,
    );
    // Relay draws a field's ring after every other skin: a plain-chrome field is left out of it.
    expect(RELAY).toContain('.hub-part-control:not([data-chrome="plain"])');
  });

  it("keeps the row's tinted band as the edit's one mark, with no start bar", () => {
    expect(COMPONENTS).toContain(".hub-scope-message-row.hub-part-row[data-editing]::after");
    expect(COMPONENTS).not.toContain("border-inline-start: var(--hub-editing-bar");
    expect(COMPONENTS).toContain(
      "background: color-mix(in srgb, var(--hub-editing-ring) 12%, transparent)",
    );
  });
});
