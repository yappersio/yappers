import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";

import type { AccountSlotEntry } from "../bridge/accountsBridge";
import type { LoadState } from "../state/canonical/canonicalStore";
import type { OnboardingStage } from "../features/onboarding/model/deriveStage";
import { I18nProvider } from "../i18n/I18nProvider";
import { AppContent } from "./AppStates";

function account(overrides: Partial<AccountSlotEntry>): AccountSlotEntry {
  return {
    slot: "a".repeat(16),
    label: "Deniz",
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
    ...overrides,
  };
}

function render(
  state: LoadState,
  onboardingStage: OnboardingStage,
  accounts?: readonly AccountSlotEntry[] | null,
): string {
  return renderToStaticMarkup(
    <I18nProvider initialPreference="en" systemLanguages={["en"]}>
      <AppContent state={state} onboardingStage={onboardingStage} onRetry={() => {}} onRefresh={async () => {}}
        accounts={accounts} />
    </I18nProvider>,
  );
}

function startupError(code: string, accounts?: readonly AccountSlotEntry[] | null): string {
  return render({ kind: "error", code }, { kind: "startup_error", code }, accounts);
}

describe("startup schema rejection", () => {
  it("offers Recover data beside Start fresh and Retry for an unreadable database", () => {
    const markup = startupError("store_io_failed");
    expect(markup).toContain("Recover data");
    expect(markup).toContain("Start fresh");
    expect(markup).toContain("Retry");
    expect(markup).toContain("We will set the damaged data aside");
    expect(markup).toContain("Nothing is deleted.");
  });

  it("offers Recover data on every failure that can move the data aside", () => {
    for (const code of [
      "store_schema_reset_required",
      "store_io_failed",
      "store_corrupt",
      "pairing_journal_failed",
      "store_open_failed",
      "store_version_unreadable",
      "keystore_unavailable_persistent",
    ]) {
      const markup = startupError(code);
      expect(markup, code).toContain("Recover data");
      expect(markup, code).toContain("Start fresh");
      expect(markup, code).toContain("set the damaged data aside");
      expect(markup, code).toContain("Nothing is deleted.");
    }
  });

  it("never offers Recover data where the data cannot be moved aside", () => {
    for (const code of [
      "store_unavailable",
      "store_busy",
      "store_disk_full",
      "keystore_unavailable",
      "deadhand_wipe_unfinished",
    ]) {
      expect(startupError(code), code).not.toContain("Recover data");
    }
  });
  it("offers to start fresh with the data kept aside instead of a false retry", () => {
    const markup = startupError("store_schema_reset_required");
    expect(markup).toContain("Unsupported data version");
    expect(markup).toContain("Starting fresh keeps it in a renamed folder.");
    expect(markup).toContain("store_schema_reset_required");
    expect(markup).toContain("Start fresh");
    expect(markup).not.toContain("Retry");
  });

  it("keeps transient startup failures retryable without claiming schema preservation", () => {
    const markup = startupError("backend_unavailable");
    expect(markup).toContain("Yappers isn\u2019t responding");
    expect(markup).toContain("Yappers isn&#x27;t responding.");
    expect(markup).toMatch(/<button[^>]*data-variant="primary"/);
    expect(markup).toContain("Retry");
    expect(markup).not.toContain("Starting fresh keeps it in a renamed folder.");
  });

  it("names an unreadable store by its own title and keeps Retry", () => {
    const markup = startupError("store_unavailable");
    expect(markup).toContain("Local data could not be read");
    expect(markup).toContain("<button");
  });

  it("keeps a keystore refusal retry-only", () => {
    const markup = startupError("keystore_unavailable");
    expect(markup).toContain("Unlock your keychain");
    expect(markup).toContain("Retry");
    expect(markup).not.toContain('data-variant="danger"');
  });

  it("offers a persistent keystore refusal a fresh start after its warning", () => {
    const markup = startupError("keystore_unavailable_persistent");
    expect(markup).toContain("Your keychain keeps refusing");
    expect(markup).toContain("refused several times");
    expect(markup).toContain("Start fresh");
    expect(markup).toContain('data-variant="danger"');
  });

  it("sends an unreadable version to an update first, with Start fresh still available", () => {
    const markup = startupError("store_version_unreadable");
    expect(markup).toContain("Update Yappers first");
    expect(markup).toContain("moves the data aside; nothing is deleted");
    expect(markup).toContain('data-variant="danger"');
  });

  it("offers Recover data as a secondary action for data a newer app wrote", () => {
    const markup = startupError("store_needs_newer_app");
    expect(markup).toContain("Update Yappers first");
    expect(markup).toContain("Recover data");
    expect(markup).toContain('data-variant="secondary"');
    expect(markup).toContain("Retry");
    expect(markup).not.toContain("Start fresh");
    expect(markup).not.toContain('data-variant="danger"');
  });

  it("keeps a held data folder and a full disk retry-only", () => {
    const busy = startupError("store_busy");
    expect(busy).toContain("Another program is using your data");
    expect(busy).toContain("Retry");
    expect(busy).not.toContain('data-variant="danger"');
    const full = startupError("store_disk_full");
    expect(full).toContain("The disk is full");
    expect(full).toContain("Retry");
    expect(full).not.toContain('data-variant="danger"');
  });

  it("keeps an unfinished wipe retry-only", () => {
    const markup = startupError("deadhand_wipe_unfinished");
    expect(markup).toContain("Finish cleanup first");
    expect(markup).toContain("Retry");
    expect(markup).not.toContain('data-variant="danger"');
  });

  it("explains a fresh start that could not run or move the folder", () => {
    expect(startupError("startup_fresh_start_unavailable")).toContain("Start fresh isn&#x27;t available");
    expect(startupError("startup_fresh_start_failed")).toContain("Your data wasn&#x27;t moved");
  });
});

describe("the startup picker", () => {
  it("shows the account list instead of an error card when no account is open", () => {
    const markup = startupError("account_no_open", [
      account({ label: "Work", unreadCount: 2, autoOpen: true }),
    ]);
    expect(markup).toContain("Choose an account");
    expect(markup).toContain("Start with this account");
    expect(markup).toContain("2 unread");
    expect(markup).not.toContain("Yappers could not open");
    expect(markup).not.toContain("Save logs");
  });
});

describe("startup failures with accounts on the device", () => {
  function withAccounts(code: string, entries: AccountSlotEntry[]): string {
    return startupError(code, entries);
  }

  it("offers the duplicate copy and only the two account actions, never Start fresh", () => {
    const markup = withAccounts("account_duplicate_on_device", [
      account({ active: true, slot: "b".repeat(16), state: "attention",
        lastFailure: "account_duplicate_on_device" }),
      account({ slot: "c".repeat(16) }),
    ]);
    expect(markup).toContain("This account is already on this device.");
    expect(markup).toContain("Use another account");
    expect(markup).toContain("Remove this account from this device");
    expect(markup).not.toContain("Start fresh");
    expect(markup).not.toContain("Retry");
  });

  it("shows the switch-busy line with Retry after a drain timeout", () => {
    const markup = withAccounts("account_switch_drain_timeout", [
      account({ active: true, slot: "b".repeat(16), state: "attention",
        lastFailure: "account_switch_drain_timeout" }),
      account({ slot: "c".repeat(16) }),
    ]);
    expect(markup).toContain("That account is still closing. Try again in a moment.");
    expect(markup).toContain("Retry");
    expect(markup).not.toContain("Start fresh");
  });

  it("adds Use another account and Remove to every other failure when a second account exists", () => {
    const markup = withAccounts("store_corrupt", [
      account({ active: true, slot: "b".repeat(16), state: "attention", lastFailure: "store_corrupt" }),
      account({ slot: "c".repeat(16) }),
    ]);
    expect(markup).toContain("Use another account");
    expect(markup).toContain("Remove this account from this device");
    expect(markup).toContain("Retry");
    expect(markup).toContain("Start fresh");
  });

  it("keeps Remove without a second account, and drops both at root scope", () => {
    const one = withAccounts("store_corrupt", [
      account({ active: true, slot: "b".repeat(16), state: "attention", lastFailure: "store_corrupt" }),
    ]);
    expect(one).not.toContain("Use another account");
    expect(one).toContain("Remove this account from this device");
    const root = withAccounts("store_io_failed", []);
    expect(root).not.toContain("Use another account");
    expect(root).not.toContain("Remove this account from this device");
  });
});

describe("startup loading", () => {
  it("shows nothing but a busy status until the delay passes", () => {
    const markup = render({ kind: "loading" }, { kind: "startup_loading" });
    expect(markup).toContain('role="status"');
    expect(markup).toContain('aria-busy="true"');
    expect(markup).not.toContain("data-shown");
    expect(markup).not.toContain("Opening Yappers");
    expect(markup).not.toContain('data-scope="onboarding-card"');
  });
});
