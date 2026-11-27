import type { ReactElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { MemoryRouter } from "react-router";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { unblockContact, type AppSnapshot, type ContactSnapshot } from "../../bridge/backend";
import { I18nProvider } from "../../i18n/I18nProvider";
import { enCatalog } from "../../i18n/catalogs/en";
import { canonicalStore } from "../../state/canonical/canonicalStore";
import { byRole } from "../../test/markup";

import { ContactSection } from "./ContactSection";
import { initialRelationshipMutationSession } from "./peopleSessionStore";
import { PersonCard } from "./PersonCard";
import {
  isContactBlocked,
  runUnblockContact,
  unblockContactRequest,
  unblockErrorMessage,
} from "./unblockContact";

vi.mock("../../bridge/backend", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../../bridge/backend")>()),
  unblockContact: vi.fn(),
}));

const TEXT = enCatalog.people;
const ACCOUNT_ID = "a".repeat(64);
const YUKI = "b".repeat(64);

function blocked(accountId = YUKI): ContactSnapshot {
  return {
    accountId,
    state: "blocked",
    requestId: null,
    profile: { displayName: "Yuki", about: null, status: null, hasAvatar: false, photoHash: null, banner: null, revision: 1, automated: false },
    canAccept: false,
    canIgnore: false,
    canBlock: false,
  };
}

beforeEach(() => {
  vi.mocked(unblockContact).mockReset();
});

describe("unblockContactRequest", () => {
  it("asks before lifting the block, saying no friendship comes back", async () => {
    const run = vi.fn(async () => ({ ok: true as const }));
    const request = unblockContactRequest(YUKI, "Yuki", TEXT, run, () => true);
    expect(request.title).toBe("Unblock Yuki?");
    expect(request.description).toBe("You won't be friends again; you can send a new request.");
    expect(request.confirmLabel).toBe("Unblock");
    expect(request.tone).toBe("neutral");
    expect(run).not.toHaveBeenCalled();
    await expect(request.action?.(new AbortController().signal)).resolves.toEqual({ ok: true });
    expect(run).toHaveBeenCalledTimes(1);
  });

  it("closes on its own once the person is not blocked anymore", () => {
    let still = true;
    const request = unblockContactRequest(YUKI, "Yuki", TEXT, async () => ({ ok: true }), () => still);
    still = false;
    expect(request.target?.isCurrent()).toBe(false);
    expect(request.target?.invalidatedMessage).toBe("This person isn't blocked anymore.");
  });
});

describe("runUnblockContact", () => {
  it("lifts the block and refreshes the lists from the snapshot it returns", async () => {
    const snapshot = { revision: 7 } as unknown as AppSnapshot;
    vi.mocked(unblockContact).mockResolvedValue(snapshot);
    const onSnapshot = vi.fn();
    await expect(runUnblockContact(YUKI, onSnapshot, TEXT)).resolves.toEqual({ ok: true });
    expect(unblockContact).toHaveBeenCalledWith(YUKI);
    expect(onSnapshot).toHaveBeenCalledWith(snapshot);
  });

  it("maps a refusal to its words and refreshes nothing", async () => {
    vi.mocked(unblockContact).mockRejectedValue({ code: "contact_not_blocked" });
    const onSnapshot = vi.fn();
    await expect(runUnblockContact(YUKI, onSnapshot, TEXT)).resolves.toEqual({
      ok: false,
      message: "This person isn't blocked anymore.",
    });
    expect(onSnapshot).not.toHaveBeenCalled();
  });

  it("says any other refusal in People's own words", () => {
    expect(unblockErrorMessage("friend_network_unavailable", TEXT)).toBe("Connection is not ready.");
    expect(unblockErrorMessage("backend_unavailable", TEXT)).toContain("Detail code: backend_unavailable");
  });
});

describe("isContactBlocked", () => {
  afterEach(() => canonicalStore.setState(canonicalStore.getInitialState(), true));

  it("reads the canonical snapshot's contacts", () => {
    expect(isContactBlocked(YUKI)).toBe(false);
    canonicalStore.setState({
      loadState: {
        kind: "ready",
        snapshot: { account: { state: "ready", contacts: [blocked()] } },
      },
    } as unknown as Partial<ReturnType<typeof canonicalStore.getState>>);
    expect(isContactBlocked(YUKI)).toBe(true);
    expect(isContactBlocked("c".repeat(64))).toBe(false);
  });
});

describe("the Unblock action", () => {
  function render(node: ReactElement): string {
    return renderToStaticMarkup(
      <MemoryRouter initialEntries={["/people"]}>
        <I18nProvider initialPreference="en" systemLanguages={["en"]}>
          {node}
        </I18nProvider>
      </MemoryRouter>,
    );
  }

  it("stands on each row of People > Blocked, besides the row's More and context menus", () => {
    const html = render(
      <ContactSection
        state="blocked"
        title="Blocked"
        icon={null}
        contacts={[blocked()]}
        duplicateNameAccountIds={new Set()}
        relationship={initialRelationshipMutationSession}
        highlightedContactId={null}
        onHighlightChange={() => undefined}
        selectedContactId={null}
        onSelect={() => undefined}
        onAction={() => undefined}
        onBlock={() => undefined}
        onUnblock={() => undefined}
        onRemoveFriend={() => undefined}
      />,
    );
    expect(byRole(html, "button", "Unblock Yuki")).not.toBeNull();
    expect(byRole(html, "button", "More actions for Yuki")).not.toBeNull();
  });

  it("stands on a blocked person's card", () => {
    const html = render(
      <PersonCard
        accountId={ACCOUNT_ID}
        contact={blocked()}
        relationship={initialRelationshipMutationSession}
        onAction={() => undefined}
        onBlock={() => undefined}
        onUnblock={() => undefined}
        onRemoveFriend={() => undefined}
      />,
    );
    expect(byRole(html, "button", "Unblock")).not.toBeNull();
  });
});
