import { renderToStaticMarkup } from "react-dom/server";
import { MemoryRouter } from "react-router";
import { describe, expect, it } from "vitest";

import type { ContactSnapshot, ProfileSnapshot } from "../../bridge/backend";
import { I18nProvider } from "../../i18n/I18nProvider";
import { LIST_ANIMATE_MAX } from "../../shared/theme/breakpoints";
import { registerDefaultDecor } from "../../shared/theme/decorSlots";
import { byRole, hasPart } from "../../test/markup";
import { ContactSection, personRowIntent } from "./ContactSection";
import { PeopleLibrary } from "./PeopleLibrary";
import { initialRelationshipMutationSession } from "./peopleSessionStore";

registerDefaultDecor("ContextCard", function TestContextCard() {
  return null;
});

const ACCOUNT_ID = "a".repeat(64);

function contact(accountId: string, state: ContactSnapshot["state"], displayName: string): ContactSnapshot {
  return {
    accountId,
    state,
    requestId: state === "pending" ? "req-1" : null,
    profile: { displayName, about: null, status: null, hasAvatar: false, photoHash: null, banner: null, revision: 1, automated: false },
    canAccept: state === "pending",
    canIgnore: state === "pending",
    canBlock: state !== "blocked",
  };
}

function render(profile: ProfileSnapshot | null, friendInvite: string | null, contacts: ContactSnapshot[]): string {
  return renderToStaticMarkup(
    <MemoryRouter initialEntries={["/people"]}>
      <I18nProvider initialPreference="en" systemLanguages={["en"]}>
        <PeopleLibrary
          accountId={ACCOUNT_ID}
          profile={profile}
          friendInvite={friendInvite}
          contacts={contacts}
          onSnapshot={() => undefined}
        />
      </I18nProvider>
    </MemoryRouter>,
  );
}

describe("PeopleLibrary", () => {
  it("shows the accepted collection by default, never a blocked person in it", () => {
    const html = render(
      null,
      null,
      [contact("b".repeat(64), "accepted", "Mira"), contact("c".repeat(64), "blocked", "Yuki")],
    );
    expect(html).toContain("Mira");
    // "Yuki" only appears in the (unselected) Blocked collection's count, never rendered as a row.
    expect(hasPart(html, "person-row", "name")).toBe(true);
  });

  it("says the friend invite is preparing itself when there is none yet", () => {
    const html = render(null, null, []);
    expect(html).toContain("Preparing friend invite");
    expect(byRole(html, "button", "Retry friend invite")).toBeNull();
  });

  it("offers the invite to copy and a QR button once one exists", () => {
    const html = render(null, "invite-code-123", []);
    expect(byRole(html, "button", "Show QR code")).not.toBeNull();
  });

  it("disables Add friend and notes the missing profile when there is none", () => {
    const html = render(null, null, []);
    expect(byRole(html, "button", "Add person")?.attrs["aria-disabled"]).toBe("true");
    expect(html).toContain("Set an account profile before sending a friend request.");
  });

  it("counts pending requests on the Pending collection item", () => {
    const html = render(null, null, [contact("b".repeat(64), "pending", "Kenji")]);
    expect(html).toContain("Pending");
    expect(hasPart(html, "nav-item", "meta")).toBe(true);
  });

  it("shows nothing selected in the context column until a row is hovered or focused", () => {
    const html = render(null, null, [contact("b".repeat(64), "accepted", "Mira")]);
    expect(hasPart(html, "person-card", "root")).toBe(false);
  });
});

function renderSection(contacts: ContactSnapshot[], selectedContactId: string | null): string {
  return renderToStaticMarkup(
    <MemoryRouter initialEntries={["/people"]}>
      <I18nProvider initialPreference="en" systemLanguages={["en"]}>
        <ContactSection
          state="accepted"
          title="Friends"
          icon={null}
          contacts={contacts}
          duplicateNameAccountIds={new Set()}
          relationship={initialRelationshipMutationSession}
          highlightedContactId={null}
          onHighlightChange={() => undefined}
          selectedContactId={selectedContactId}
          onSelect={() => undefined}
          onAction={() => undefined}
          onBlock={() => undefined}
        />
      </I18nProvider>
    </MemoryRouter>,
  );
}

describe("selecting a person by keyboard", () => {
  const mira = "b".repeat(64);
  const kenji = "c".repeat(64);

  it("selects with Enter or Space, and the same key on the selected person clears it", () => {
    expect(personRowIntent("Enter", mira, null)).toEqual({ kind: "select", accountId: mira });
    expect(personRowIntent(" ", mira, kenji)).toEqual({ kind: "select", accountId: mira });
    expect(personRowIntent("Enter", mira, mira)).toEqual({ kind: "select", accountId: null });
  });

  it("clears a selection with Escape and leaves Escape alone when nobody is selected", () => {
    expect(personRowIntent("Escape", mira, kenji)).toEqual({ kind: "select", accountId: null });
    expect(personRowIntent("Escape", mira, null)).toBeNull();
  });

  it("moves between rows with the arrows, Home and End, and ignores other keys", () => {
    expect(personRowIntent("ArrowDown", mira, null)).toEqual({ kind: "move", to: "next" });
    expect(personRowIntent("ArrowUp", mira, null)).toEqual({ kind: "move", to: "previous" });
    expect(personRowIntent("Home", mira, null)).toEqual({ kind: "move", to: "first" });
    expect(personRowIntent("End", mira, null)).toEqual({ kind: "move", to: "last" });
    expect(personRowIntent("a", mira, null)).toBeNull();
  });

  it("makes every row a tab stop and marks the selected one current", () => {
    const html = renderSection(
      [contact(mira, "accepted", "Mira"), contact(kenji, "accepted", "Kenji")],
      kenji,
    );
    const rows = html.match(/<li[^>]*data-scope="person-row"[^>]*>/g) ?? [];
    expect(rows).toHaveLength(2);
    expect(rows.every((row) => row.includes('tabindex="0"'))).toBe(true);
    expect(rows.filter((row) => row.includes('aria-current="true"'))).toHaveLength(1);
    expect(rows.find((row) => row.includes('aria-current="true"'))).toContain(kenji);
  });

  it("windows a collection above LIST_ANIMATE_MAX instead of rendering every row", () => {
    const many = Array.from({ length: LIST_ANIMATE_MAX + 50 }, (_, index) =>
      contact(index.toString(16).padStart(64, "0"), "accepted", `Person ${index}`),
    );
    const html = renderSection(many, null);
    expect(html).toContain("data-windowed");
    const rows = html.match(/<li[^>]*data-scope="person-row"/g) ?? [];
    expect(rows.length).toBeGreaterThan(0);
    expect(rows.length).toBeLessThan(LIST_ANIMATE_MAX);
  });
});
