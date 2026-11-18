// The preview's recovery job (design: data-recovery-mode.md). It answers the six `salvage_*` /
// old-data commands over one mutable journal, so every screen state is a real state the commands
// reach: available, scanned, importing with categories landing one by one, completed, failed,
// skipped, and the Settings list with its delete. `recover_data_and_restart` reloads into the offer
// world, as the host restarts.

import { previewAccountKey } from "./ids.mjs";

const SOURCE_NAME = "hub-2026-11-14";
const SOURCE_PATH = `C:\\Users\\Deniz\\AppData\\Local\\io.yappers.app\\${SOURCE_NAME}`;
const CATEGORY_KEYS = [
  "keys",
  "identity",
  "profile",
  "friends",
  "blocks",
  "spaces",
  "dm_history",
  "backup_buddies",
  "held_copies",
  "settings",
  "sent_files",
];

const DEFAULT_CATEGORIES = {
  keys: { label: "Account and device keys", read: 1 },
  identity: { label: "Identity", read: 1 },
  profile: { label: "Profile", read: 1 },
  friends: { label: "Friends", read: 213, damaged: 2 },
  blocks: { label: "Blocked and ignored people", read: 14 },
  spaces: { label: "Spaces", read: 12 },
  dm_history: { label: "DM history", read: 48_120, damaged: 37 },
  backup_buddies: { label: "Backup buddies", read: 3 },
  held_copies: { label: "Backups you keep for friends", read: 2 },
  settings: { label: "Settings", read: 4 },
  sent_files: { label: "Files you sent", read: 310, bytes: 1_200_000_000 },
};

const DEFAULT_OLD_DATA = [
  {
    name: SOURCE_NAME,
    path: SOURCE_PATH,
    bytes: 2_734_003_200,
    modifiedMs: 1_760_000_000_000,
    hasDatabase: true,
    hasVault: true,
  },
  {
    name: "hub-2026-10-02",
    path: "C:\\Users\\Deniz\\AppData\\Local\\io.yappers.app\\hub-2026-10-02",
    bytes: 480_000_000,
    modifiedMs: 1_725_000_000_000,
    hasDatabase: true,
    hasVault: false,
  },
];

function categoryOutcome(overrides) {
  if (overrides.outcome !== undefined) return overrides.outcome;
  if (overrides.done === true) return overrides.note_code ? "noted" : "imported";
  if (overrides.another_version === true) return "another_version";
  if (overrides.unreadable === true) return "unreadable";
  if (overrides.not_found === true) return "not_found";
  return "skipped";
}

function categoryDto(key, overrides = {}) {
  const base = DEFAULT_CATEGORIES[key] ?? { label: key, read: 0 };
  return {
    key,
    label: base.label,
    read: base.read ?? 0,
    damaged: base.damaged ?? 0,
    skipped: 0,
    bytes: base.bytes ?? 0,
    done: false,
    available: true,
    another_version: false,
    unreadable: false,
    not_found: false,
    outcome: categoryOutcome(overrides),
    note_code: null,
    ...overrides,
  };
}

function initialCategories(config) {
  const overrides = config.categories ?? {};
  return Object.fromEntries(
    CATEGORY_KEYS.map((key) => [key, categoryDto(key, overrides[key] ?? {})]),
  );
}

function initialStatus(config) {
  const state = config.state ?? "available";
  return {
    state,
    source: state === "unavailable" ? null : SOURCE_PATH,
    account_id: config.accountReadable === false ? null : "a".repeat(64),
    old_device_id: "b".repeat(64),
    old_device_generation: 1,
    root_readable: config.rootReadable !== false,
    root_needs_password: config.rootNeedsPassword === true,
    device_readable: config.deviceReadable !== false,
    categories: initialCategories(config),
    error: config.error ?? null,
    reminder_at_ms:
      state === "completed"
        ? config.reminderAtMs ?? null
        : null,
    updated_at_ms: Date.now(),
  };
}

function statusDto(journal) {
  return {
    ...journal,
    categories: CATEGORY_KEYS.map((key) => ({ ...journal.categories[key] })),
  };
}

export function createSalvageBackend(world) {
  const config = world.salvage ?? {};
  const journal = initialStatus(config);
  let oldData = structuredClone(config.oldData ?? DEFAULT_OLD_DATA);
  let importTimer = null;
  let importing = null;
  let busy = false;

  const commands = new Set([
    "salvage_status",
    "salvage_scan",
    "salvage_import",
    "salvage_skip",
    "list_old_data",
    "delete_old_data",
    "recover_data_and_restart",
  ]);

  function touch() {
    journal.updated_at_ms = Date.now();
  }

  function stopImport() {
    if (importTimer !== null) window.clearTimeout(importTimer);
    importTimer = null;
    importing = null;
  }

  function finishImport() {
    importing = null;
    importTimer = null;
    journal.state = config.failCode ? "failed" : "completed";
    journal.error = config.failCode ?? null;
    touch();
  }

  function stepImport() {
    const queue = importing;
    if (queue === null || queue.length === 0) {
      finishImport();
      return;
    }
    const key = queue.shift();
    const category = journal.categories[key];
    if (category !== undefined) {
      category.done = true;
      category.outcome = category.note_code === null ? "imported" : "noted";
      category.read = category.read === 0 ? 1 : category.read;
      category.skipped = config.failCode === "salvage_disk_full" ? category.read : category.skipped;
    }
    touch();
    if (queue.length === 0) {
      finishImport();
      return;
    }
    importTimer = window.setTimeout(stepImport, config.importStepMs ?? 350);
  }

  async function invoke(command, args = {}) {
    switch (command) {
      case "salvage_status":
        return statusDto(journal);
      case "salvage_scan": {
        if (busy) throw { code: "salvage_busy" };
        if (journal.source === null) throw { code: "salvage_source_missing" };
        busy = true;
        try {
          await new Promise((resolve) =>
            window.setTimeout(resolve, config.scanDelayMs ?? 650),
          );
          journal.state = "scanned";
          journal.error = null;
          touch();
          return statusDto(journal);
        } finally {
          busy = false;
        }
      }
      case "salvage_import": {
        const names = Array.isArray(args.categories) ? args.categories : [];
        if (names.length === 0 || names.some((name) => !CATEGORY_KEYS.includes(name))) {
          throw { code: "salvage_category_invalid" };
        }
        if (busy) throw { code: "salvage_busy" };
        if (journal.source === null) throw { code: "salvage_unavailable" };
        if (journal.root_needs_password && !args.password) {
          throw { code: "salvage_password_required" };
        }
        if (config.password && args.password !== config.password) {
          throw { code: "salvage_root_unreadable" };
        }
        stopImport();
        journal.state = "importing";
        journal.error = null;
        for (const key of names) {
          const category = journal.categories[key];
          if (category !== undefined) {
            category.done = false;
            category.outcome = "skipped";
          }
        }
        touch();
        importing = [...names];
        importTimer = window.setTimeout(stepImport, config.importStepMs ?? 350);
        return statusDto(journal);
      }
      case "salvage_skip": {
        stopImport();
        journal.state = "skipped";
        touch();
        return statusDto(journal);
      }
      case "list_old_data":
        return oldData.map((row) => ({
          path: row.path,
          name: row.name,
          bytes: row.bytes,
          modified_ms: row.modifiedMs,
          has_database: row.hasDatabase,
          has_vault: row.hasVault,
        }));
      case "delete_old_data": {
        await new Promise((resolve) => window.setTimeout(resolve, 250));
        oldData = oldData.filter((row) => row.path !== args.path);
        if (journal.source === args.path) {
          journal.source = null;
          journal.state = "unavailable";
          journal.reminder_at_ms = null;
          touch();
        }
        return null;
      }
      case "recover_data_and_restart": {
        window.localStorage.setItem(previewAccountKey("hub.recovery.offer.v1"), "pending");
        const url = new URL(window.location.href);
        url.searchParams.set("scenario", "recovery-offer");
        url.searchParams.set("run", "none");
        url.searchParams.delete("startupError");
        window.location.assign(url);
        return new Promise(() => {});
      }
      default:
        throw { code: "mock_command_failed" };
    }
  }

  return {
    handles: (command) => commands.has(command),
    invoke,
  };
}
