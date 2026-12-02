import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";

import type { SalvageCategory, SalvageStatus } from "../../bridge/salvageBridge";
import { I18nProvider } from "../../i18n/I18nProvider";
import {
  SalvageFlowView,
  categoryState,
  isPasswordFailure,
  salvagePhase,
} from "./SalvageFlowView";

function category(overrides: Partial<SalvageCategory> = {}): SalvageCategory {
  return {
    key: "profile",
    label: "Profile",
    read: 2,
    damaged: 0,
    skipped: 0,
    bytes: 0,
    done: false,
    available: true,
    anotherVersion: false,
    unreadable: false,
    notFound: false,
    outcome: "skipped",
    noteCode: null,
    ...overrides,
  };
}

function status(overrides: Partial<SalvageStatus> = {}): SalvageStatus {
  return {
    state: "scanned",
    source: "C:\\data\\hub-old",
    accountId: "a".repeat(64),
    oldDeviceId: "b".repeat(64),
    oldDeviceGeneration: 1,
    rootReadable: true,
    rootNeedsPassword: false,
    deviceReadable: true,
    categories: [
      category({ key: "keys", label: "Account and device keys", read: 1 }),
      category({ key: "profile" }),
      category({ key: "friends", read: 213, damaged: 2 }),
      category({ key: "blocks", read: 14 }),
      category({ key: "spaces", read: 12 }),
      category({ key: "dm_history", read: 48_120, damaged: 37 }),
      category({ key: "backup_buddies", read: 3 }),
      category({ key: "held_copies", read: 2 }),
      category({ key: "settings", read: 4 }),
      category({ key: "sent_files", read: 310, bytes: 1_200_000_000 }),
    ],
    error: null,
    reminderAtMs: null,
    updatedAtMs: 1,
    ...overrides,
  };
}

function render(
  value: SalvageStatus | null,
  options: {
    loading?: boolean;
    scanning?: boolean;
    busy?: boolean;
    errorCode?: string | null;
    selected?: ReadonlySet<string>;
    passwordNeeded?: boolean;
    accountReady?: boolean;
    locale?: "en" | "tr";
  } = {},
): string {
  return renderToStaticMarkup(
    <I18nProvider
      initialPreference={options.locale ?? "en"}
      systemLanguages={[options.locale ?? "en"]}
    >
      <SalvageFlowView
        portal={false}
        status={value}
        loading={options.loading ?? false}
        scanning={options.scanning ?? false}
        busy={options.busy ?? false}
        errorCode={options.errorCode ?? null}
        selected={
          options.selected ??
          new Set(
            value === null
              ? []
              : value.categories
                  .filter((row) => row.available && !row.done)
                  .map((row) => row.key),
          )
        }
        password=""
        passwordNeeded={options.passwordNeeded ?? false}
        accountReady={options.accountReady ?? true}
        onClose={() => {}}
        onScan={() => {}}
        onToggle={() => {}}
        onPasswordChange={() => {}}
        onImport={() => {}}
        onSkip={() => {}}
        onOpenSettings={() => {}}
      />
    </I18nProvider>,
  );
}

describe("the recovery phases", () => {
  it("maps each journal state to one screen", () => {
    expect(salvagePhase(null, true, false)).toBe("loading");
    expect(salvagePhase(status({ state: "available" }), false, false)).toBe("offer");
    expect(salvagePhase(status({ state: "available" }), false, true)).toBe("scanning");
    expect(salvagePhase(status({ state: "scanned" }), false, false)).toBe("select");
    expect(salvagePhase(status({ state: "importing" }), false, false)).toBe("importing");
    expect(salvagePhase(status({ state: "completed" }), false, false)).toBe("completed");
    expect(salvagePhase(status({ state: "failed" }), false, false)).toBe("failed");
    expect(salvagePhase(status({ state: "skipped" }), false, false)).toBe("stopped");
    expect(salvagePhase(status({ state: "cancelled" }), false, false)).toBe("stopped");
    expect(salvagePhase(status({ state: "unavailable" }), false, false)).toBe("unavailable");
  });
});

describe("the recovery screen", () => {
  it("offers recovery without promising that anything was deleted", () => {
    const html = render(status({ state: "available", categories: [] }));
    expect(html).toContain("Recover your old data");
    expect(html).toContain("Your old data is kept aside. Nothing was deleted.");
    expect(html).toContain("Recover data");
    expect(html).toContain("Not now");
    expect(html).not.toContain('data-part="categories"');
  });

  it("shows the scan's categories with counts, states and the required keys", () => {
    const html = render(status());
    expect(html).toContain("What we found");
    expect(html).toContain("Account and device keys");
    expect(html).toContain("Required · Available · 1 read");
    expect(html).toContain("Friends");
    expect(html).toContain("Available · 213 read · 2 damaged rows will be skipped");
    expect(html).toContain("DM history");
    expect(html).toContain("Available · 48,120 read · 37 damaged rows will be skipped");
    expect(html).not.toContain("Mailbox tickets");
    expect(html).toContain("Recover selected");
  });

  it("states another version, an unreadable table and a missing table honestly", () => {
    const html = render(
      status({
        categories: [
          category({ key: "keys", read: 1 }),
          category({
            key: "spaces",
            available: false,
            anotherVersion: true,
            outcome: "another_version",
            read: 0,
          }),
          category({
            key: "blocks",
            available: false,
            unreadable: true,
            outcome: "unreadable",
            read: 0,
          }),
          category({
            key: "friends",
            available: false,
            notFound: true,
            outcome: "not_found",
            read: 0,
          }),
          category({ key: "settings", read: 4 }),
        ],
      }),
    );
    expect(html).toContain("Written by another version, can&#x27;t be read");
    expect(html).toContain("Couldn&#x27;t be read");
    expect(html).toContain("Not found in the old data");
  });

  it("shows the password field only when the old vault asks for one", () => {
    expect(render(status())).not.toContain("Old app password");
    const html = render(status({ rootNeedsPassword: true }), { passwordNeeded: true });
    expect(html).toContain("Old app password");
    expect(html).toContain("The password that protected the old data on this device.");
  });

  it("keeps an unreadable vault as the ordinary failure when no field is showing", () => {
    const html = render(status(), {
      errorCode: "salvage_root_unreadable",
      passwordNeeded: false,
    });
    expect(html).not.toContain("Old app password");
    expect(html).toContain("The old account&#x27;s recovery key could not be opened.");
  });

  it("keeps an unreadable vault as the field's error while the field shows", () => {
    const html = render(status({ rootNeedsPassword: true }), {
      errorCode: "salvage_device_unreadable",
      passwordNeeded: true,
    });
    expect(html).toContain("Old app password");
    expect(html).toContain("The old device key could not be opened.");
    expect(html).not.toContain('role="alert"');
  });

  it("treats only a requested password as a password failure without the field", () => {
    expect(isPasswordFailure("salvage_password_required", false)).toBe(true);
    expect(isPasswordFailure("salvage_root_unreadable", false)).toBe(false);
    expect(isPasswordFailure("salvage_device_unreadable", false)).toBe(false);
    expect(isPasswordFailure("salvage_root_unreadable", true)).toBe(true);
    expect(isPasswordFailure("salvage_device_unreadable", true)).toBe(true);
    expect(isPasswordFailure("salvage_import_failed", true)).toBe(false);
  });

  it("says the account key is missing and which categories remain", () => {
    const html = render(status({ rootReadable: false }));
    expect(html).toContain("The account key isn&#x27;t on this device");
    expect(html).toContain("Messages, files and settings can still be recovered.");
    expect(html).toContain("Required · Needs the account key · 1 read");
    expect(html).toContain("Needs the account key · 213 read");
    const noAccount = render(status({ rootReadable: false }), { accountReady: false });
    expect(noAccount).toContain("Only settings can be recovered until then.");
    expect(noAccount).toContain("After the account is restored · 48,120 read");
    expect(noAccount).toContain("After the account is restored · 310 read");
  });

  it("names the device key when DM history cannot read it", () => {
    const html = render(status({ deviceReadable: false }));
    expect(html).toContain("Needs the old device key · 48,120 read");
  });

  it("follows an import with its done count and Skip", () => {
    const html = render(
      status({
        state: "importing",
        categories: [
          category({ key: "keys", read: 1, done: true, outcome: "imported" }),
          category({ key: "profile", done: true, outcome: "imported" }),
          category({ key: "friends", read: 213, damaged: 2 }),
          category({ key: "settings", read: 4 }),
        ],
      }),
      { busy: false },
    );
    expect(html).toContain("Bringing your data back");
    expect(html).toContain("2 categories done.");
    expect(html).toContain('aria-label="Details"');
    expect(html).toContain("Skip");
    expect(html).not.toContain("Recover selected");
  });

  it("sums what finished and repeats that the old folder stays", () => {
    const html = render(
      status({
        state: "completed",
        categories: [
          category({ key: "keys", read: 1, done: true, outcome: "imported" }),
          category({
            key: "friends",
            read: 213,
            damaged: 2,
            done: true,
            outcome: "imported",
          }),
          category({ key: "settings", read: 4, skipped: 1, done: true, outcome: "imported" }),
        ],
      }),
      { selected: new Set() },
    );
    expect(html).toContain("Recovery finished");
    expect(html).toContain("218 items recovered. 2 damaged rows skipped. 1 item skipped.");
    expect(html).toContain("Your old data is kept in a separate folder until you delete it.");
    expect(html).toContain("Open Settings &gt; Storage");
    expect(html).not.toContain("You can delete it in Settings");
  });

  it("words a noted category's code instead of calling it recovered", () => {
    const html = render(
      status({
        state: "completed",
        categories: [
          category({
            key: "dm_history",
            done: true,
            outcome: "noted",
            noteCode: "database_unreadable",
            read: 48_120,
          }),
          category({ key: "friends", read: 213, outcome: "skipped" }),
        ],
      }),
      { selected: new Set() },
    );
    expect(html).toContain("The old database couldn&#x27;t be read");
    expect(html).not.toContain("push-settings.json");
    expect(html).not.toContain("Recovered");
    expect(html).toContain("Not recovered");
    expect(html).toContain("0 items recovered.");
    expect(html).not.toContain("48,120 read");
    expect(html).not.toContain("213 read");
  });

  it("words a noted category's code in Turkish too", () => {
    const html = render(
      status({
        state: "completed",
        categories: [
          category({
            key: "dm_history",
            done: true,
            outcome: "noted",
            noteCode: "database_unreadable",
            read: 48_120,
          }),
        ],
      }),
      { selected: new Set(), locale: "tr" },
    );
    expect(html).toContain("Eski veritabanı okunamadı");
    expect(html).not.toContain("The old database");
    expect(html).not.toContain("Kurtarıldı");
    expect(html).not.toContain("okundu");
  });

  it("keeps the finished screen without a Settings button before an account exists", () => {
    const html = render(status({ state: "completed" }), { selected: new Set(), accountReady: false });
    expect(html).toContain("Recovery finished");
    expect(html).not.toContain("Open Settings &gt; Storage");
  });

  it("names a failed import and offers the remaining categories again", () => {
    const html = render(status({ state: "failed", error: "salvage_import_failed" }));
    expect(html).toContain("Recovery stopped");
    expect(html).toContain("Recovery stopped before it finished. Try again; completed categories are kept.");
    expect(html).toContain("Try again");
  });

  it("never offers a retry on another account's data", () => {
    const html = render(status({ state: "failed", error: "salvage_wrong_account" }));
    expect(html).toContain("This data belongs to a different account.");
    expect(html).not.toContain("Recover selected");
    expect(html).not.toContain("Try again");
  });

  it("keeps an explicit stop quiet and recoverable", () => {
    const html = render(status({ state: "skipped" }));
    expect(html).toContain("Recovery stopped");
    expect(html).toContain("Your old data is still kept aside.");
    expect(html).toContain("Recover selected");
  });

  it("shows the no-data answer", () => {
    const html = render(status({ state: "unavailable", source: null, categories: [] }));
    expect(html).toContain("No old data found");
    expect(html).toContain("There is no old data folder to recover on this device.");
  });

  it("words the categories in Turkish too", () => {
    const html = render(status(), { locale: "tr" });
    expect(html).toContain("Bulduklarımız");
    expect(html).toContain("Hesap ve cihaz anahtarları");
    expect(html).toContain("Arkadaşlar");
    expect(html).toContain("Seçilenleri kurtar");
  });
});

describe("a category's state line", () => {
  const text = {
    requiredLabel: "Required",
    stateAvailable: "Available",
    stateRecovered: "Recovered",
    stateNotImported: "Not recovered",
    stateFailed: "Couldn't be recovered",
    stateAnotherVersion: "Another version",
    stateUnreadable: "Unreadable",
    stateNotFound: "Not found",
    noteAccountAlreadyRestored: "Already on this device",
    noteDatabaseUnreadable: "The old database couldn't be read",
    noteFileIndexUnreadable: "The old file list couldn't be read",
    noteFileStoreMissing: "The old files are missing",
    noteReissuedAfterDeviceChange: "Re-issued automatically",
    stateRead: (count: string) => `${count} read`,
    stateDamaged: (count: string) => `${count} damaged`,
    stateSkipped: (count: string) => `${count} skipped`,
    stateNeedsAccountKey: "Needs the account key",
    stateNeedsOldDeviceKey: "Needs the old device key",
    stateAfterAccountRestored: "After the account is restored",
  } as Parameters<typeof categoryState>[3];
  const units = {
    byte: "B",
    kibibyte: "KiB",
    mebibyte: "MiB",
    gibibyte: "GiB",
    tebibyte: "TiB",
    mebibytesPerSecond: "MiB/s",
    day: "days",
  };

  function state(
    row: SalvageCategory,
    value: SalvageStatus = status(),
  ): string {
    return categoryState(row, value, true, text, "en", units);
  }

  it("puts the required mark first and the counts after the state", () => {
    expect(
      state(category({ key: "keys", read: 1, damaged: 2, skipped: 3, bytes: 2048 })),
    ).toBe("Required · Available · 1 read · 2 damaged · 3 skipped · 2 KiB");
    expect(
      state(category({ key: "keys", done: true, outcome: "imported", read: 1 })),
    ).toBe("Required · Recovered · 1 read");
    expect(
      state(
        category({
          key: "settings",
          done: true,
          outcome: "noted",
          noteCode: "file_index_unreadable",
          read: 4,
        }),
      ),
    ).toBe("The old file list couldn't be read");
    expect(state(category({ outcome: "failed" }), status({ state: "failed" }))).toBe(
      "Couldn't be recovered",
    );
    expect(state(category({ outcome: "skipped" }), status({ state: "completed" }))).toBe(
      "Not recovered",
    );
  });

  it("keeps the import's own skipped count on a noted row", () => {
    expect(
      state(
        category({
          key: "dm_history",
          done: true,
          outcome: "noted",
          noteCode: "database_unreadable",
          read: 48_120,
          skipped: 3,
        }),
        status({ state: "completed" }),
      ),
    ).toBe("The old database couldn't be read · 3 skipped");
  });

  it("calls a finished skipped row not recovered even when the job failed", () => {
    expect(
      state(category({ done: true, outcome: "skipped" }), status({ state: "failed" })),
    ).toBe("Not recovered");
    expect(
      state(
        category({ done: false, outcome: "skipped", read: 0 }),
        status({ state: "failed" }),
      ),
    ).toBe("Available");
  });
});
