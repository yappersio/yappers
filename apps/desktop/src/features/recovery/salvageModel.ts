// The recovery table's pure rules: which categories the screen shows, which of them the host can
// import with the keys it could read, the default selection, and the totals a finished job
// reports. No copy and no commands live here, so the rules are tested on their own.

import type { SalvageCategory, SalvageStatus } from "../../bridge/salvageBridge";

/** The categories the screen shows, in the design's order. Identity is a marker, never imported. */
export const SALVAGE_CATEGORY_ORDER = [
  "keys",
  "profile",
  "friends",
  "blocks",
  "spaces",
  "dm_history",
  "backup_buddies",
  "held_copies",
  "settings",
  "sent_files",
] as const;

/** Categories whose import builds the account body and therefore needs the old root key. */
const ROOT_CATEGORIES: ReadonlySet<string> = new Set([
  "keys",
  "profile",
  "friends",
  "blocks",
  "spaces",
  "backup_buddies",
  "held_copies",
]);

export type SalvageCategoryKey = (typeof SALVAGE_CATEGORY_ORDER)[number];

/** The categories in display order that the host reported, identity left out. */
export function visibleCategories(status: SalvageStatus): SalvageCategory[] {
  const byKey = new Map(status.categories.map((category) => [category.key, category]));
  return SALVAGE_CATEGORY_ORDER.flatMap((key) => {
    const category = byKey.get(key);
    return category === undefined ? [] : [category];
  });
}

/** Whether this run can import the old keys and thereby create the account. */
function keysImportable(status: SalvageStatus): boolean {
  const keys = status.categories.find((category) => category.key === "keys");
  return keys !== undefined && keys.available && !keys.done && status.rootReadable;
}

/**
 * Whether the current keys can import this category. Keys need a readable root; the account body
 * does too; DM history and sent files need the old account id and a current account (keys in this
 * same run create one); DM history also needs its device key; settings are local files.
 */
export function canImportCategory(
  category: SalvageCategory,
  status: SalvageStatus,
  accountReady: boolean,
): boolean {
  if (!category.available || category.done) return false;
  if (category.key === "identity") return false;
  if (category.key === "settings") return true;
  if (category.key === "keys") return status.rootReadable;
  if (category.key === "dm_history") {
    return (
      status.accountId !== null &&
      status.deviceReadable &&
      (accountReady || keysImportable(status))
    );
  }
  if (category.key === "sent_files") {
    return status.accountId !== null && (accountReady || keysImportable(status));
  }
  if (ROOT_CATEGORIES.has(category.key)) return status.rootReadable;
  return false;
}

/** Why a found row cannot be imported, when the reason is worth saying instead of "Available". */
export type SalvageBlockedReason = "accountKey" | "oldDeviceKey" | "accountRestored";

/** The one reason a found row is not importable, or `null` when it is. */
export function categoryBlockedReason(
  category: SalvageCategory,
  status: SalvageStatus,
  accountReady: boolean,
): SalvageBlockedReason | null {
  if (
    !category.available ||
    category.done ||
    canImportCategory(category, status, accountReady)
  ) {
    return null;
  }
  if (category.key === "dm_history") {
    if (status.accountId === null) return "accountKey";
    if (!status.deviceReadable) return "oldDeviceKey";
    if (!accountReady && !keysImportable(status)) return "accountRestored";
  }
  if (category.key === "sent_files") {
    if (status.accountId === null) return "accountKey";
    if (!accountReady && !keysImportable(status)) return "accountRestored";
  }
  if (category.key === "keys" || ROOT_CATEGORIES.has(category.key)) {
    if (!status.rootReadable) return "accountKey";
  }
  return null;
}

/** The categories checked when the scan lands: everything importable, with keys required. */
export function defaultSelection(status: SalvageStatus, accountReady: boolean): string[] {
  return visibleCategories(status)
    .filter((category) => canImportCategory(category, status, accountReady))
    .map((category) => category.key);
}

/**
 * The names sent to `salvage_import`: the chosen importable categories plus required keys. Keys
 * always go when they can, so an account can be rebuilt even if the person only wanted settings.
 */
export function importSelection(
  status: SalvageStatus,
  selected: ReadonlySet<string>,
  accountReady: boolean,
): string[] {
  const names = visibleCategories(status)
    .filter(
      (category) =>
        selected.has(category.key) && canImportCategory(category, status, accountReady),
    )
    .map((category) => category.key);
  const keys = visibleCategories(status).find((category) => category.key === "keys");
  if (
    keys !== undefined &&
    canImportCategory(keys, status, accountReady) &&
    !names.includes("keys")
  ) {
    names.unshift("keys");
  }
  return names;
}

export interface SalvageTotals {
  read: number;
  damaged: number;
  skipped: number;
  bytes: number;
  done: number;
}

/**
 * The counts of the categories that finished, for the summary. Only an `imported` category adds
 * read, damaged and bytes: a noted or skipped row kept its scan counts but brought nothing back.
 * Its skipped rows are still real rows that were left, so they stay in the summary.
 */
export function salvageTotals(categories: readonly SalvageCategory[]): SalvageTotals {
  return categories.reduce<SalvageTotals>(
    (totals, category) => {
      if (!category.done) return totals;
      const imported = category.outcome === "imported";
      return {
        read: totals.read + (imported ? category.read : 0),
        damaged: totals.damaged + (imported ? category.damaged : 0),
        skipped: totals.skipped + category.skipped,
        bytes: totals.bytes + (imported ? category.bytes : 0),
        done: totals.done + 1,
      };
    },
    { read: 0, damaged: 0, skipped: 0, bytes: 0, done: 0 },
  );
}

/** How many categories the host has finished so far. */
export function doneCategories(categories: readonly SalvageCategory[]): number {
  return categories.reduce((count, category) => count + (category.done ? 1 : 0), 0);
}
