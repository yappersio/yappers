import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";

import type { OldData, SalvageStatus } from "../../bridge/salvageBridge";
import { I18nProvider } from "../../i18n/I18nProvider";
import {
  OldDataView,
  oldDataContents,
  oldDataRecoverable,
} from "./OldDataGroup";

function oldData(overrides: Partial<OldData> = {}): OldData {
  return {
    path: "C:\\data\\hub-2026-11-14",
    name: "hub-2026-11-14",
    bytes: 12_345_678,
    modifiedMs: 1_700_000_000_000,
    hasDatabase: true,
    hasVault: true,
    ...overrides,
  };
}

function salvage(overrides: Partial<SalvageStatus> = {}): SalvageStatus {
  return {
    state: "completed",
    source: "C:\\data\\hub-2026-11-14",
    accountId: "a".repeat(64),
    oldDeviceId: "b".repeat(64),
    oldDeviceGeneration: 1,
    rootReadable: true,
    rootNeedsPassword: false,
    deviceReadable: true,
    categories: [],
    error: null,
    reminderAtMs: 1_600_000_000_000,
    updatedAtMs: 1_700_000_000_000,
    ...overrides,
  };
}

function render(
  rows: OldData[] | null,
  status: SalvageStatus | null,
  options: { loading?: boolean; errorCode?: string | null; locale?: "en" | "tr" } = {},
): string {
  return renderToStaticMarkup(
    <I18nProvider
      initialPreference={options.locale ?? "en"}
      systemLanguages={[options.locale ?? "en"]}
    >
      <OldDataView
        rows={rows}
        salvage={status}
        loading={options.loading ?? false}
        errorCode={options.errorCode ?? null}
        busyPath={null}
        onRetry={() => {}}
        onRecover={() => {}}
        onDelete={() => {}}
      />
    </I18nProvider>,
  );
}

describe("the old data row's contents", () => {
  const text = {
    oldDataDatabase: "database",
    oldDataVault: "keys",
    oldDataContains: (parts: readonly string[]) => `Contains ${parts.join(" and ")}`,
    oldDataContainsNone: "No database or keys inside",
  } as unknown as Parameters<typeof oldDataContents>[1];

  it("names what the folder still holds", () => {
    expect(oldDataContents(oldData(), text)).toBe("Contains database and keys");
    expect(oldDataContents(oldData({ hasVault: false }), text)).toBe("Contains database");
    expect(oldDataContents(oldData({ hasDatabase: false }), text)).toBe("Contains keys");
    expect(
      oldDataContents(oldData({ hasDatabase: false, hasVault: false }), text),
    ).toBe("No database or keys inside");
  });
});

describe("whether a row can recover", () => {
  it("offers the job only for its own unfinished source", () => {
    const row = oldData();
    expect(oldDataRecoverable(row, salvage({ state: "scanned" }))).toBe(true);
    expect(oldDataRecoverable(row, salvage({ state: "failed" }))).toBe(true);
    expect(oldDataRecoverable(row, salvage({ state: "skipped" }))).toBe(true);
    expect(oldDataRecoverable(row, salvage({ state: "completed" }))).toBe(false);
    expect(oldDataRecoverable(row, salvage({ state: "unavailable", source: null }))).toBe(false);
    expect(oldDataRecoverable(row, salvage({ source: "C:\\data\\another" }))).toBe(false);
  });
});

describe("the old data group", () => {
  it("lists a folder with its date, contents, size and delete action", () => {
    const html = render([oldData()], salvage({ state: "scanned" }));
    expect(html).toContain("Old data");
    expect(html).toContain("hub-2026-11-14");
    expect(html).toContain("Old data found");
    expect(html).toContain("Contains database and keys");
    expect(html).toContain("11.8 MB");
    expect(html).toContain("Recover");
    expect(html).toContain("Delete");
  });

  it("shows the 30-day reminder as a quiet line once it is due", () => {
    const html = render([oldData()], salvage({ reminderAtMs: 1 }));
    expect(html).toContain('data-scope="old-data" data-part="reminder"');
    expect(html).toContain("Your old data is still kept aside.");
    expect(html).not.toContain('data-tone="warning"');
  });

  it("keeps the reminder quiet before its time", () => {
    const html = render([oldData()], salvage({ reminderAtMs: Date.now() + 86_400_000 }));
    expect(html).not.toContain('data-part="reminder"');
  });

  it("keeps the reminder off when its folder is no longer listed", () => {
    const html = render(
      [oldData({ path: "C:\\data\\some-other", name: "some-other" })],
      salvage({ reminderAtMs: 1 }),
    );
    expect(html).not.toContain('data-part="reminder"');
  });

  it("marks a completed recovery and offers only Delete", () => {
    const html = render([oldData()], salvage({ state: "completed" }));
    expect(html).toContain("Recovered");
    expect(html).not.toContain(">Recover<");
    expect(html).toContain("Delete");
  });

  it("renders nothing when no old folder exists", () => {
    expect(render([], salvage({ source: null, state: "unavailable" }))).toBe("");
  });

  it("shows the loading line and the failed read's Retry", () => {
    expect(render(null, null, { loading: true })).toContain("Loading");
    const failed = render(null, null, { errorCode: "bridge_validation_failed" });
    expect(failed).toContain("The old data folders could not be read.");
    expect(failed).toContain("Retry");
  });

  it("words the group in Turkish", () => {
    const html = render([oldData()], salvage({ state: "scanned" }), { locale: "tr" });
    expect(html).toContain("Eski veriler");
    expect(html).toContain("Eski veri bulundu");
    expect(html).toContain("Kurtar");
    expect(html).toContain("Sil");
  });
});
