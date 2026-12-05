import { renderToStaticMarkup } from "react-dom/server";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import type { AccountSlotEntry } from "../../bridge/accountsBridge";
import { enCatalog } from "../../i18n/catalogs/en";
import { I18nProvider } from "../../i18n/I18nProvider";
import { accountsStore } from "../../features/accounts/accountsStore";
import { listedAccountSlots, SettingsAccountsSection, whileInactiveMode } from "./SettingsAccountsSection";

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
    whileInactive: "light",
    inactiveEligible: true,
    passwordSealed: false,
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
    expect(html.match(/While not in use/g)?.length).toBeGreaterThanOrEqual(2);
    expect(html.match(/data-scope="select" data-part="trigger"/g)).toHaveLength(2);
    expect(html).toContain(enCatalog.accounts.whileInactive.lightHint);
    expect(html.match(/data-scope="info-tip" data-part="trigger"/g)).toHaveLength(1);
    expect(html.match(/data-part="avatar"[^>]*data-size="xl"/g)).toHaveLength(2);
  });

  it("offers the while-not-in-use choice only when another account exists", () => {
    accountsStore.setState({ entries: [entry()], loading: false, error: null });
    const html = draw();
    expect(html).not.toContain(enCatalog.accounts.whileInactive.label);
    expect(html).not.toContain('data-scope="select" data-part="trigger"');
  });

  it("hides the while-not-in-use choice on mobile, where only push reaches other accounts", () => {
    mobileRuntime.mobile = true;
    accountsStore.setState({
      entries: [entry(), entry({ slot: OTHER, active: false })],
      loading: false,
      error: null,
    });
    const html = draw();
    expect(html).not.toContain(enCatalog.accounts.whileInactive.label);
    expect(html).not.toContain('data-scope="select" data-part="trigger"');
  });

  it("explains sharing and its device link, and keeps a password-sealed account at Off", () => {
    accountsStore.setState({
      entries: [
        entry({ whileInactive: "seeder" }),
        entry({
          slot: OTHER,
          active: false,
          whileInactive: "light",
          inactiveEligible: false,
          passwordSealed: true,
        }),
      ],
      loading: false,
      error: null,
    });
    const html = draw();
    const text = enCatalog.accounts.whileInactive;
    expect(html).toContain(text.seederHint);
    expect(html).toContain(text.linkHint);
    expect(html).toContain(text.lockedHint);
    expect(html).not.toContain(text.lightHint);
  });

  it("names the app password only for an account it seals", () => {
    accountsStore.setState({
      entries: [
        entry(),
        entry({ slot: OTHER, active: false, inactiveEligible: false, passwordSealed: false }),
      ],
      loading: false,
      error: null,
    });
    const html = draw();
    const text = enCatalog.accounts.whileInactive;
    expect(html).toContain(text.unavailableHint);
    expect(html).not.toContain(text.lockedHint);
  });

  it("takes only the three modes from the control", () => {
    expect(whileInactiveMode("off")).toBe("off");
    expect(whileInactiveMode("light")).toBe("light");
    expect(whileInactiveMode("seeder")).toBe("seeder");
    expect(whileInactiveMode("full")).toBeNull();
  });

  it("lists no row for an abandoned empty slot beside a ready account", () => {
    accountsStore.setState({
      entries: [
        entry(),
        entry({ slot: OTHER, label: "", displayName: null, accountId: null, state: "setup", active: false,
          lastActiveAtMs: null }),
      ],
      loading: false,
      error: null,
    });
    const html = draw();
    expect(html).not.toContain(enCatalog.accounts.row.setup);
    expect(listedAccountSlots([entry(), entry({ slot: OTHER, label: "", accountId: null, state: "setup", active: false })])).toHaveLength(1);
  });

  it("shows the state a slot needs attention or is not set up", () => {
    accountsStore.setState({
      entries: [
        entry({ state: "attention", lastFailure: "store_corrupt" }),
        entry({ slot: OTHER, label: "Second", displayName: null, accountId: null, state: "setup", active: false,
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
