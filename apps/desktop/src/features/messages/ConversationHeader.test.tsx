import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";

import type { ContactSnapshot } from "../../bridge/backend";
import { I18nProvider } from "../../i18n/I18nProvider";
import { byRole, isPressed } from "../../test/markup";

import { ConversationHeader } from "./ConversationHeader";

const contact = {
  accountId: "b".repeat(64),
  state: "accepted",
  profile: { displayName: "Kenji Sato", status: "Out shooting" },
} as unknown as ContactSnapshot;

function render(sharedOpen: boolean, locale: "en" | "tr" = "en") {
  return renderToStaticMarkup(
    <I18nProvider initialPreference={locale} systemLanguages={[locale]}>
      <ConversationHeader
        accountId={"a".repeat(64)}
        contact={contact}
        sharedOpen={sharedOpen}
        onShowProfile={() => undefined}
        onToggleShared={() => undefined}
        headingRef={null}
      />
    </I18nProvider>,
  );
}

describe("ConversationHeader's shared-content button (test round 1, T23)", () => {
  it("opens the panel of the conversation's media, files and links, named by what it holds", () => {
    const html = render(false);
    expect(byRole(html, "button", "Shared media, files and links")).not.toBeNull();
    expect(isPressed(html, "Shared media, files and links")).toBe(false);
  });

  it("reads as pressed while the panel is open", () => {
    expect(isPressed(render(true), "Shared media, files and links")).toBe(true);
  });

  it("speaks Turkish", () => {
    const turkish = "Payla\u{15f}\u{131}lan medya, dosya ve ba\u{11f}lant\u{131}lar";
    expect(byRole(render(false, "tr"), "button", turkish)).not.toBeNull();
  });

  it("offers the peer's profile from the header's person button", () => {
    expect(byRole(render(false), "button", "Kenji Sato's profile")).not.toBeNull();
  });
});
