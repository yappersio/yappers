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
    ...overrides,
  };
}

function render(entries: readonly AccountSlotEntry[]): string {
  return renderToStaticMarkup(
    <I18nProvider initialPreference="en" systemLanguages={["en"]}>
      <AccountPicker accounts={entries} />
    </I18nProvider>,
  );
}

describe("the startup picker", () => {
  it("lists every account with its badge and one checked auto-open box", () => {
    const markup = render([
      entry({ slot: "a".repeat(16), label: "Deniz" }),
      entry({ slot: "b".repeat(16), label: "Work", autoOpen: true, unreadCount: 3 }),
      entry({ slot: "c".repeat(16), label: "", displayName: "Mert", unreadCount: 120 }),
    ]);
    expect(markup).toContain("Choose an account");
    expect(markup).toContain("Start with this account");
    expect(markup).toContain("3 unread");
    expect(markup).toContain("99+");
    expect(markup.match(/data-account-picker-row/g)).toHaveLength(3);
    expect(markup.match(/checked=""/g)).toHaveLength(1);
    expect(markup).toContain("Start Work");
    expect(markup).toContain("Start Mert");
  });

  it("shows Add account and the empty line without an account", () => {
    const markup = render([]);
    expect(markup).toContain("Add account");
    expect(markup).toContain("No accounts on this device yet.");
    expect(markup).not.toContain("data-account-picker-row");
  });

  it("names a setup and an attention row by their state", () => {
    const markup = render([
      entry({ slot: "a".repeat(16), state: "setup", accountId: null, lastActiveAtMs: null }),
      entry({ slot: "b".repeat(16), state: "attention", lastFailure: "store_corrupt" }),
    ]);
    expect(markup).toContain("Not set up yet");
    expect(markup).toContain("Needs attention");
  });
});
