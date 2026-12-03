import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";

import type { AccountSlotEntry } from "../../bridge/accountsBridge";
import { I18nProvider } from "../../i18n/I18nProvider";
import { AccountPicker } from "./AccountPicker";

function entry(overrides: Partial<AccountSlotEntry>): AccountSlotEntry {
  return {
    slot: "a".repeat(16),
    label: "Deniz",
    displayName: null,
    accountId: "1".repeat(64),
    hasAvatar: false,
    active: false,
    state: "ready",
    lastFailure: null,
    lastActiveAtMs: 1_784_900_900_000,
    pushWaiting: false,
    autoOpen: false,
    unreadCount: 0,
    whileInactive: "light",
    inactiveEligible: true,
    passwordSealed: false,
    ...overrides,
  };
}

function render(entries: readonly AccountSlotEntry[], preference: "en" | "tr" = "en"): string {
  return renderToStaticMarkup(
    <I18nProvider initialPreference={preference} systemLanguages={[preference]}>
      <AccountPicker accounts={entries} />
    </I18nProvider>,
  );
}

describe("the startup picker", () => {
  it("lists every account with its state and one checked auto-open box", () => {
    const markup = render([
      entry({ slot: "a".repeat(16), label: "Deniz" }),
      entry({ slot: "b".repeat(16), label: "Work", autoOpen: true, unreadCount: 3 }),
      entry({ slot: "c".repeat(16), label: "", displayName: "Mert", unreadCount: 120 }),
    ]);
    expect(markup).toContain("Choose an account");
    expect(markup).toContain("Open at start");
    expect(markup).toContain("3 unread");
    expect(markup).toContain("120 unread");
    expect(markup.match(/data-account-picker-row/g)).toHaveLength(3);
    expect(markup.match(/checked=""/g)).toHaveLength(1);
    expect(markup).toContain("Start Work");
    expect(markup).toContain("Start Mert");
  });

  it("gives the name the row-title role and the state the caption role", () => {
    const markup = render([
      entry({ slot: "a".repeat(16), label: "Deniz" }),
      entry({ slot: "b".repeat(16), label: "Work", unreadCount: 3 }),
    ]);
    expect(markup).toContain('data-type="row-title"');
    expect(markup).toMatch(/data-type="caption"[^>]*>3 unread</);
    expect(markup).toContain('data-size="16"');
    expect(markup).toMatch(/type="checkbox"/);
    expect(markup).toMatch(/data-type="caption">Open at start</);
    expect(markup).toContain('aria-label="Open Deniz at start"');
    expect(markup).toContain('aria-label="Open Work at start"');
    expect(markup).not.toMatch(/<input[^>]*aria-labelledby[^>]*>/);
    // The checkbox root keeps a class of its own (the primitive drops hub-* caller classes).
    expect(markup).toMatch(/class="[^"]*\baccount-picker-auto\b/);
  });

  it("gives every two-line row the shared 40 px account avatar", () => {
    const markup = render([
      entry({ slot: "a".repeat(16), label: "Deniz" }),
      entry({ slot: "b".repeat(16), label: "Work", unreadCount: 3 }),
    ]);
    expect(markup.match(/data-part="avatar"[^>]*data-size="xl"/g)).toHaveLength(2);
    expect(markup.match(/data-scope="avatar"[^>]*data-size="xl"/g)).toHaveLength(2);
  });

  it("keeps the full checkbox name in Turkish while the visible label stays short", () => {
    const markup = render([entry({ slot: "a".repeat(16), label: "Deniz" })], "tr");
    expect(markup).toMatch(/data-type="caption">Açılışta aç</);
    expect(markup).toContain('aria-label="Deniz hesabını açılışta aç"');
  });

  it("describes the start control with its state without renaming it", () => {
    const markup = render([
      entry({ slot: "a".repeat(16), label: "Deniz", state: "attention" }),
    ]);
    expect(markup).toContain('aria-label="Start Deniz"');
    expect(markup).toContain('aria-describedby="account-picker-state-' + "a".repeat(16) + '"');
  });

  it("leads with the line that stays true in both account modes", () => {
    const markup = render([]);
    expect(markup).toContain(
      "Pick the account to open. You still get message notifications from the others.",
    );
    expect(markup).not.toContain("stay offline");
    expect(render([], "tr")).toContain(
      "Açılacak hesabı seç. Diğerlerinden de mesaj bildirimi almaya devam edersin.",
    );
  });

  it("shows Add account and the empty line without an account", () => {
    const markup = render([]);
    expect(markup).toContain("Add account");
    expect(markup).toContain("No accounts on this device yet.");
    expect(markup).not.toContain("data-account-picker-row");
  });

  it("names an attention row by its state", () => {
    const markup = render([
      entry({ slot: "b".repeat(16), state: "attention", lastFailure: "store_corrupt" }),
    ]);
    expect(markup).toContain("Needs attention");
  });

  // A never-onboarded slot (a fresh start's, or one a failed first launch left) is not an
  // account: it is never listed as "Unnamed account".
  it("never lists a slot that holds no account yet", () => {
    const markup = render([
      entry({ slot: "a".repeat(16), label: "", state: "setup", accountId: null, lastActiveAtMs: null }),
      entry({ slot: "b".repeat(16), label: "Deniz" }),
      entry({ slot: "c".repeat(16), label: "Work" }),
    ]);
    expect(markup.match(/data-account-picker-row/g)).toHaveLength(2);
    expect(markup).not.toContain("Unnamed account");
    expect(markup).not.toContain("Not set up yet");
    expect(render([entry({ state: "setup", accountId: null, label: "" })])).toContain(
      "No accounts on this device yet.",
    );
  });

  // A real account whose name has not loaded yet stays listed, as it always was.
  it("keeps a real account whose name is not loaded yet", () => {
    const markup = render([entry({ label: "", displayName: null })]);
    expect(markup.match(/data-account-picker-row/g)).toHaveLength(1);
    expect(markup).toContain("Unnamed account");
  });
});
