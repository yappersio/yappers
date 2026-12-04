import { describe, expect, it } from "vitest";

import type { AccountSlotEntry } from "../../bridge/accountsBridge";
import { enCatalog } from "../../i18n/catalogs/en";
import { accountMenuItems } from "./accountMenu";

function entry(overrides: Partial<AccountSlotEntry> = {}): AccountSlotEntry {
  return {
    slot: "0123456789abcdef",
    label: "Work",
    displayName: null,
    accountId: "a".repeat(64),
    hasAvatar: false,
    active: false,
    state: "ready",
    lastFailure: null,
    lastActiveAtMs: null,
    pushWaiting: false,
    autoOpen: false,
    unreadCount: 0,
    whileInactive: "light",
    inactiveEligible: true,
    passwordSealed: false,
    ...overrides,
  };
}

function description(value: AccountSlotEntry): string | undefined {
  const [group] = accountMenuItems({
    entries: [value],
    text: enCatalog.accounts,
    icon: () => null,
    onSelect: () => undefined,
  });
  const row = group.kind === "group" ? group.items[0] : undefined;
  return row !== undefined && row.kind === "checkbox" ? row.description : undefined;
}

describe("the account switcher rows", () => {
  it("shows the unread badge a light runtime recorded", () => {
    expect(description(entry({ unreadCount: 4 }))).toBe("4 unread");
    expect(description(entry({ unreadCount: 0, pushWaiting: true }))).toBe("New activity");
    expect(description(entry())).toBeUndefined();
  });

  it("keeps attention ahead of the count", () => {
    expect(description(entry({ state: "attention", unreadCount: 4 }))).toBe("Needs attention");
  });

  it("leaves a never-onboarded slot out, as the picker does", () => {
    const rows = accountMenuItems({
      entries: [entry({ slot: "1".repeat(16) }), entry({ slot: "2".repeat(16), state: "setup", accountId: null, label: "" })],
      text: enCatalog.accounts,
      icon: () => null,
      onSelect: () => undefined,
    });
    const group = rows[0];
    expect(group.kind === "group" ? group.items.map((row) => row.id) : []).toEqual([`account-${"1".repeat(16)}`]);
    expect(accountMenuItems({ entries: [entry({ state: "setup", accountId: null })], text: enCatalog.accounts, icon: () => null, onSelect: () => undefined })).toEqual([]);
  });
});
