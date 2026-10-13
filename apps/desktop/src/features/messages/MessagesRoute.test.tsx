import { renderToStaticMarkup } from "react-dom/server";
import { MemoryRouter } from "react-router";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import type { ContactSnapshot } from "../../bridge/backend";
import { I18nProvider } from "../../i18n/I18nProvider";
import { createDefaultUiLayout } from "../../state/layout/schema";
import { uiLayoutStore } from "../../state/layout/uiLayoutStore";
import { byRole, parseMarkup, textContent, type MarkupNode } from "../../test/markup";
import { MessagesRoute } from "./MessagesRoute";

// SSR's Zustand hook otherwise reads getInitialState() (document=null), even
// after this fixture setState. Feed selectors the real current store snapshot;
// the actual MessagesRoute, eligibility, chooser links and empty-state render remain.
vi.mock("../../state/layout/uiLayoutStore", async (importActual) => {
  const actual = await importActual<typeof import("../../state/layout/uiLayoutStore")>();
  return {
    ...actual,
    useUiLayoutStore: <Selected,>(selector: (state: ReturnType<typeof actual.uiLayoutStore.getState>) => Selected): Selected =>
      selector(actual.uiLayoutStore.getState()),
  };
});

const ACCOUNT = "a".repeat(64);
const savedDocument = uiLayoutStore.getState().document;
beforeEach(() => uiLayoutStore.setState({ document: createDefaultUiLayout(ACCOUNT) }));
afterEach(() => uiLayoutStore.setState({ document: savedDocument }));
function contact(id: string, name: string, state: ContactSnapshot["state"]): ContactSnapshot {
  return { accountId: id.repeat(64), state, requestId: state === "pending" ? "pending-request" : null,
    profile: { displayName: name, about: null, status: null, hasAvatar: false, banner: null, revision: 1 },
    canAccept: state === "pending", canIgnore: state === "pending", canBlock: state !== "blocked" };
}
function part(node: MarkupNode, scope: string, name: string): MarkupNode | null {
  if (node.attrs["data-scope"] === scope && node.attrs["data-part"] === name) return node;
  for (const child of node.children) { const result = part(child, scope, name); if (result !== null) return result; }
  return null;
}
function render(contacts: ContactSnapshot[], locale: "en" | "tr") {
  return renderToStaticMarkup(<MemoryRouter initialEntries={["/messages/classic"]}><I18nProvider initialPreference={locale} systemLanguages={[locale]}><MessagesRoute view="classic" accountId={ACCOUNT} contacts={contacts} canonicalRevision={1} onSnapshot={() => undefined} /></I18nProvider></MemoryRouter>);
}

describe("Messages chooser copy", () => {
  it.each(["en", "tr"] as const)("keeps the %s named choice and accepted-only links without an unrelated history caption", (locale) => {
    const html = render([contact("b", "Deniz", "accepted"), contact("c", "Pending Person", "pending"), contact("d", "Blocked Person", "blocked")], locale);
    const chooser = part(parseMarkup(html), "messages-chooser", "root");
    expect(chooser).not.toBeNull();
    expect(textContent(part(chooser as MarkupNode, "empty-state", "title") as MarkupNode)).toBe(locale === "en" ? "Pick someone to talk to" : "Konuşacak birini seç");
    expect(part(chooser as MarkupNode, "empty-state", "description")).toBeNull();
    const card = part(chooser as MarkupNode, "messages-chooser", "card") as MarkupNode;
    expect(card.tag).toBe("a");
    expect(card.attrs.href).toBe(`/messages/classic/${"b".repeat(64)}`);
    expect(textContent(card)).toContain("Deniz");
    expect(textContent(chooser as MarkupNode)).not.toContain("Pending Person");
    expect(textContent(chooser as MarkupNode)).not.toContain("Blocked Person");
  });

  it.each(["en", "tr"] as const)("retains the %s no-friends prerequisite and People action", (locale) => {
    const html = render([contact("c", "Pending Person", "pending")], locale);
    expect(html).toContain(locale === "en" ? "No friends yet" : "Henüz arkadaş yok");
    expect(html).toContain(locale === "en" ? "Once you and someone accept each other as friends" : "Biriyle birbirinizi arkadaş olarak kabul ettiğinizde");
    expect(byRole(html, "button", locale === "en" ? "Go to People" : "Kişiler'e git")).not.toBeNull();
  });
});
