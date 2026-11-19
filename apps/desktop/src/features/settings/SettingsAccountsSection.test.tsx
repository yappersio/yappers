import { renderToStaticMarkup } from "react-dom/server";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import type { AccountSlotEntry } from "../../bridge/accountsBridge";
import { enCatalog } from "../../i18n/catalogs/en";
import { I18nProvider } from "../../i18n/I18nProvider";
import { accountsStore } from "../../features/accounts/accountsStore";
import { SettingsAccountsSection } from "./SettingsAccountsSection";

const mobileRuntime = vi.hoisted(() => ({ mobile: false }));
vi.mock("../../shared/platform/mobileRuntime", () => ({
  isMobileRuntime: () => mobileRuntime.mobile,
}));

const ACTIVE = "0123456789abcdef";
const OTHER = "fedcba9876543210";

function entry(overrides: Partial<AccountSlotEntry> = {}): AccountSlotEntry {
  return {
    slot: ACTIVE,
    label: "Work",
    displayName: "Deniz",
    accountId: "a".repeat(64),
    hasAvatar: false,
    active: true,
    state: "ready",
    lastFailure: null,
    lastActiveAtMs: 1_784_900_900_000,
    pushWaiting: false,
    autoOpen: false,
    unreadCount: 0,
    ...overrides,
  };
}

function draw(): string {
  return renderToStaticMarkup(
    <I18nProvider initialPreference="en" systemLanguages={["en"]}>
      <SettingsAccountsSection />
    </I18nProvider>,
  );
}

beforeEach(() => {
  // SSR reads the store's construction snapshot; this specimen supplies its current fixture.
  vi.spyOn(accountsStore, "getInitialState").mockImplementation(accountsStore.getState);
});

afterEach(() => {
  vi.restoreAllMocks();
  mobileRuntime.mobile = false;
  accountsStore.setState({ entries: null, loading: false, error: null });
});

describe("Settings › Accounts", () => {
  it("names every row, shows the last use and offers Remove only on the open account", () => {
    accountsStore.setState({
      entries: [
        entry(),
        entry({ slot: OTHER, label: "", displayName: "Aiko", active: false, lastActiveAtMs: 1_784_800_000_000 }),
      ],
      loading: false,
      error: null,
    });
    const html = draw();
    expect(html.match(/Name on this device/g)).toHaveLength(2);
    expect(html).toContain("Work");
    expect(html).toContain('placeholder="Aiko"');
    expect(html).toContain(enCatalog.accounts.remove.ok);
    expect(html).toContain(enCatalog.accounts.remove.inactive);
    expect(html).toContain(enCatalog.accounts.keepConnected.label);
    expect(html).toContain(enCatalog.accounts.keepConnected.description);
    expect(html.match(/role="switch"/g)).toHaveLength(1);
    expect(html.match(/data-scope="info-tip" data-part="trigger"/g)).toHaveLength(1);
    expect(html.match(/data-part="avatar"[^>]*data-size="xl"/g)).toHaveLength(2);
  });

  it("offers the light-mode switch only when another account exists", () => {
    accountsStore.setState({ entries: [entry()], loading: false, error: null });
    const html = draw();
    expect(html).not.toContain(enCatalog.accounts.keepConnected.label);
    expect(html).not.toContain('role="switch"');
  });

  it("hides the light-mode switch on mobile, where no light runtime exists", () => {
    mobileRuntime.mobile = true;
    accountsStore.setState({
      entries: [entry(), entry({ slot: OTHER, active: false })],
      loading: false,
      error: null,
    });
    const html = draw();
    expect(html).not.toContain(enCatalog.accounts.keepConnected.label);
    expect(html).not.toContain('role="switch"');
  });

  it("shows the state a slot needs attention or is not set up", () => {
    accountsStore.setState({
      entries: [
        entry({ state: "attention", lastFailure: "store_corrupt" }),
        entry({ slot: OTHER, label: "", displayName: null, accountId: null, state: "setup", active: false,
          lastActiveAtMs: null }),
      ],
      loading: false,
      error: null,
    });
    const html = draw();
    expect(html).toContain(enCatalog.accounts.row.attention);
    expect(html).toContain(enCatalog.accounts.row.setup);
  });
});
