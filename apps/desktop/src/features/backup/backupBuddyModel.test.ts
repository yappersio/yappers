import { expect, it, vi } from "vitest";
import { invoke } from "@tauri-apps/api/core";
import { backupIsStale, backupTrustNotice, buddyProtection, holdingBuddies, protectingBuddies,
  backupStatusDetails, partialSaveWarning } from "./backupBuddyModel";
import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { I18nProvider } from "../../i18n/I18nProvider";
import { exportAccountBackup, loadAccountBackupStatus } from "../settings/accountStateExport";
import { BackupExportResult, turnOffFriendBackups } from "../settings/SettingsAccountBackupGroup";
import { supportedLocales } from "../../i18n/locale";
import { loadCatalog } from "../../i18n/catalogs/loadCatalog";
import type { AccountBackupStatus, BackupBuddyStatus } from "../settings/accountStateExport";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));
vi.mock("../../shared/storage/scopedStorage", async (original) => ({
  ...await original<typeof import("../../shared/storage/scopedStorage")>(),
  accountStorage: { getItem: () => null },
  deviceStorage: { getItem: () => null },
}));

const now = 1_800_000_000_000;

function buddy(facts: Partial<BackupBuddyStatus> = {}): BackupBuddyStatus {
  return { accountId: "aiko", trusted: false, trustsBack: false, verifiedAtMs: null,
    holdingBytes: null, ...facts };
}

function status(buddies: BackupBuddyStatus[], enabled = true): AccountBackupStatus {
  return { enabled, buddies, ownBackup: { createdAtMs: now - 15 * 86400_000, bytes: 1000,
    versionCounter: "2" }, waitingForUnlock: false, unverified: true, heldForOthers: 0,
    heldBytes: 0, importPending: false };
}

it("reports a no-op or stale trust change and nothing when it applied", () => {
  expect(backupTrustNotice("recorded")).toBeNull();
  expect(backupTrustNotice("alreadyKnown")).toBe("alreadyKnown");
  expect(backupTrustNotice("stale")).toBe("stale");
});

it("derives one trust state from both directions and the verification", () => {
  // trusted, trustsBack → none / requested / trusted / mutual / verified.
  expect(buddyProtection(undefined)).toBe("none");
  expect(buddyProtection(buddy())).toBe("none");
  expect(buddyProtection(buddy({ trustsBack: true }))).toBe("requested");
  expect(buddyProtection(buddy({ trusted: true }))).toBe("trusted");
  expect(buddyProtection(buddy({ trusted: true, trustsBack: true }))).toBe("mutual");
  expect(buddyProtection(buddy({ trusted: true, trustsBack: true, verifiedAtMs: now })))
    .toBe("verified");
  // A verification only counts once both sides trust.
  expect(buddyProtection(buddy({ trustsBack: true, verifiedAtMs: now }))).toBe("requested");
  expect(buddyProtection(buddy({ trusted: true, verifiedAtMs: now }))).toBe("trusted");
});

it("claims protection only from mutual trust with a verified newest copy", () => {
  const oneSided = buddy({ trusted: true });
  const requested = buddy({ trustsBack: true });
  const mutual = buddy({ trusted: true, trustsBack: true });
  const verified = buddy({ trusted: true, trustsBack: true, verifiedAtMs: now });
  const verifiedWithHolding = buddy({ trusted: true, trustsBack: true, verifiedAtMs: now,
    holdingBytes: 48_213 });
  expect(protectingBuddies(status([oneSided, requested, mutual]))).toEqual([]);
  expect(protectingBuddies(status([verified]))).toEqual([verified]);
  expect(protectingBuddies(status([verifiedWithHolding]))).toEqual([verifiedWithHolding]);
  // The rule is the old protectingFriends one: off means no protection is asserted.
  expect(protectingBuddies(status([verified], false))).toEqual([]);
  expect(protectingBuddies(null)).toEqual([]);
});

it("claims a kept copy only where holdingBytes proves it", () => {
  const held = buddy({ holdingBytes: 48_213 });
  const heldOneSided = buddy({ trusted: true, holdingBytes: 48_213 });
  const empty = buddy({ holdingBytes: 0 });
  expect(holdingBuddies(status([held, buddy()]))).toEqual([held]);
  expect(holdingBuddies(status([heldOneSided]))).toEqual([heldOneSided]);
  expect(holdingBuddies(status([empty]))).toEqual([empty]);
  expect(holdingBuddies(status([]))).toEqual([]);
  expect(holdingBuddies(null)).toEqual([]);
});

it("waits fourteen days from the newest backup or verification, and needs selected buddies", () => {
  const verified = buddy({ trusted: true, trustsBack: true, verifiedAtMs: now - 86400_000 });
  expect(backupIsStale(status([verified]), now)).toBe(false);
  expect(backupIsStale(status([buddy({ trusted: true })]), now)).toBe(true);
  expect(backupIsStale(status([buddy()]), now)).toBe(false);
  expect(backupIsStale(status([verified], false), now)).toBe(false);
});

it("reads continuation rows through the status bridge and keeps withdrawal states distinct", async () => {
  const verified = buddy({ trusted: true, trustsBack: true, verifiedAtMs: now });
  const first = Array(65_536).fill(buddy());
  first[0] = buddy({ trusted: true });
  const signed = { ...buddy(), withdrawn: true };
  vi.mocked(invoke).mockResolvedValue({ ...status(first, false), importUnavailable: true,
    buddyPages: [[verified, signed]] });
  const loaded = await loadAccountBackupStatus();
  expect(backupIsStale({ ...loaded, enabled: true }, now)).toBe(false);
  expect(backupStatusDetails(loaded)).toMatchObject({
    importUnavailable: true, unsigned: 2, unconfirmed: 1,
  });
  expect(protectingBuddies({ ...loaded, enabled: true })).toEqual([verified]);
  expect(protectingBuddies(loaded)).toEqual([]);
});

it("rejects a malformed continuation and inconsistent withdrawal flags", async () => {
  for (const row of [{}, { ...buddy(), withdrawn: "no" }, { ...buddy({ trusted: true }), withdrawn: true }]) {
    vi.mocked(invoke).mockResolvedValue({ ...status([]), buddyPages: [[row]] });
    const loaded = await loadAccountBackupStatus();
    expect(backupStatusDetails(loaded).unavailable).toBe(true);
    expect(protectingBuddies(loaded)).toEqual([]);
  }
});

it.each(supportedLocales)("loads the backup warnings through the %s settings catalog", async locale => {
  const { settings } = await loadCatalog(locale);
  expect(settings).toHaveProperty("accountBackupWarnings.partial", expect.any(String));
  expect(settings).toHaveProperty("accountBackupWarnings.partialUnconfirmed", expect.any(String));
});

it.each([0, 3])("saves Off before asking for signatures on %i outstanding grants", async count => {
  const stopped = status(Array.from({ length: count }, () => buddy({ trusted: true })), false);
  vi.mocked(invoke).mockClear().mockResolvedValueOnce({ status: stopped, outcome: "alreadyKnown" });
  const apply = vi.fn();
  const password = vi.fn(async () => {
    expect(apply).toHaveBeenCalledWith(stopped);
    return null;
  });
  await turnOffFriendBackups("owner", apply, password, () => true);
  expect(invoke).toHaveBeenCalledExactlyOnceWith("set_backup_buddies", {
    accountId: "owner", peerAccountIds: [], trusted: false, rootPassword: null,
  });
  expect(apply).toHaveBeenCalledWith(stopped);
  expect(password).toHaveBeenCalledTimes(count ? 1 : 0);
  expect(backupStatusDetails(stopped).unsigned).toBe(count);
});

it("does not send a withdrawal password after an account change", async () => {
  const stopped = status([buddy({ trusted: true })], false);
  vi.mocked(invoke).mockClear().mockResolvedValueOnce({ status: stopped, outcome: "alreadyKnown" });
  let current = true;
  await turnOffFriendBackups("owner", vi.fn(), async () => {
    current = false;
    return "test-only";
  }, () => current);
  expect(invoke).toHaveBeenCalledTimes(1);
});

it.each(supportedLocales)("distinguishes durable and uncertain partial saves in %s", async locale => {
  const { settings } = await loadCatalog(locale);
  const copy = settings.accountBackupWarnings;
  expect(partialSaveWarning("account_export_partial_saved")).toBe("partial");
  expect(partialSaveWarning("account_export_partial_unconfirmed")).toBe("partialUnconfirmed");
  expect(copy.partial).not.toBe(copy.partialUnconfirmed);
  expect(partialSaveWarning("account_export_incomplete")).toBeNull();
  expect(settings.accountBackupFriendsOffDescription).not.toBe(copy.unconfirmed);
  expect(copy.unsigned).not.toBe(copy.unconfirmed);
});

it.each(["account_export_partial_saved", "account_export_partial_unconfirmed"])(
  "renders %s from the native export command as a warning", async code => {
    vi.mocked(invoke).mockRejectedValueOnce({ code });
    const result = await exportAccountBackup("a".repeat(64), "en", "", "Backup");
    expect(invoke).toHaveBeenCalledWith("export_account_backup", expect.anything());
    const html = renderToStaticMarkup(createElement(I18nProvider, {
      initialPreference: "en", systemLanguages: ["en"],
      children: createElement(BackupExportResult, { result }),
    }));
    expect(html).toContain('data-settings-result="warning"');
    const copy = (await loadCatalog("en")).settings.accountBackupWarnings;
    expect(html).toContain(code === "account_export_partial_saved" ? copy.partial : copy.partialUnconfirmed);
  },
);
