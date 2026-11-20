import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";

import type { AccountSlotEntry } from "../../bridge/accountsBridge";
import { I18nProvider } from "../../i18n/I18nProvider";
import { accountsMessages } from "../../i18n/catalogs/en/accounts";
import { byRole } from "../../test/markup";
import { AccountChoiceMenu } from "./AccountChoiceMenu";
import { LockAccountSwitch } from "../lock/LockAccountSwitch";

function entry(overrides: Partial<AccountSlotEntry>): AccountSlotEntry {
  return {
    slot: "a".repeat(16),
    label: "Work",
    displayName: null,
    accountId: null,
    hasAvatar: false,
    active: false,
    state: "ready",
    lastFailure: null,
    lastActiveAtMs: 1,
    pushWaiting: false,
    autoOpen: false,
    unreadCount: 0,
    whileInactive: "light",
    inactiveEligible: true,
    passwordSealed: false,
    ...overrides,
  };
}

function render(node: React.ReactNode): string {
  return renderToStaticMarkup(
    <I18nProvider initialPreference="en" systemLanguages={["en"]}>{node}</I18nProvider>,
  );
}

describe("the quiet account list", () => {
  it("is absent with one account", () => {
    expect(render(
      <LockAccountSwitch entries={[entry({ active: true })]} text={accountsMessages} locale="en" />,
    )).toBe("");
  });

  it("lists labels and avatars only, with no state line or message data", () => {
    const html = render(
      <AccountChoiceMenu
        defaultOpen
        label={accountsMessages.menu.switch}
        entries={[
          entry({ active: true, label: "Deniz", displayName: "Deniz Aydin" }),
          entry({
            slot: "b".repeat(16),
            label: "Work",
            displayName: "Deniz Yılmaz",
            state: "attention",
            lastFailure: "store_corrupt",
            pushWaiting: true,
          }),
        ]}
        text={accountsMessages}
        onSelect={() => undefined}
      />,
    );
    expect(byRole(html, "group", "Switch account")).not.toBeNull();
    expect(html).toContain("Deniz");
    expect(html).toContain("Work");
    expect(html).not.toContain("Deniz Yılmaz");
    expect(html).not.toContain("Needs attention");
    expect(html).not.toContain("New activity");
    expect(html).not.toContain("hub-part-dot");
    expect(html).not.toContain("Last used");
  });

  it("leaves the open account out for Use another account", () => {
    const html = render(
      <AccountChoiceMenu
        defaultOpen
        onlyInactive
        label={accountsMessages.startup.other}
        entries={[
          entry({ active: true, label: "Deniz" }),
          entry({ slot: "b".repeat(16), label: "Work" }),
        ]}
        text={accountsMessages}
        onSelect={() => undefined}
      />,
    );
    expect(html).toContain("Work");
    expect(html).not.toContain("Deniz");
  });
});
