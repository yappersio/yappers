// The accounts on this device (#156, spec section 7): the host's account slots, the page's
// bind to the open one, adding, switching, renaming and removing an account, the switcher
// avatar, and the app-level `accounts-phase` event the host sends when a switch begins. Every
// answer is checked before a screen reads it. A slot is 16 lowercase hex characters; an
// argument that is not one never reaches the host.

import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";

import { isSlot } from "../shared/storage/scopedStorage";
import { BridgeValidationError } from "./commandErrors";
import {
  array,
  assertBoolean,
  assertClosedValue,
  assertSafeCount,
  assertScopedId,
  exactKeys,
  record,
  U32_MAX,
} from "./scopedValidation";

/** The app-level event the host sends as a switch begins. */
export const ACCOUNTS_PHASE_EVENT = "accounts-phase";

/** The app-level event a routed wake sends when it marks another slot waiting. */
export const ACCOUNTS_PUSH_WAKE_EVENT = "accounts-push-wake";

/** The phases `accounts-phase` names. */
export const ACCOUNTS_PHASES = ["switching"] as const;
export type AccountsPhase = (typeof ACCOUNTS_PHASES)[number];

/** A slot's state: `setup` holds no account yet; `attention` failed to open last time. */
export const ACCOUNT_SLOT_STATES = ["ready", "setup", "attention"] as const;
export type AccountSlotState = (typeof ACCOUNT_SLOT_STATES)[number];

/**
 * What an account does while it is not the one in use (multi-account Seeder): nothing but push,
 * notices of messages and calls, or notices plus keeping its Spaces and files available.
 */
export const WHILE_INACTIVE_MODES = ["off", "light", "seeder"] as const;
export type WhileInactiveMode = (typeof WHILE_INACTIVE_MODES)[number];

/** The longest label the host keeps, in characters. */
export const ACCOUNT_LABEL_MAX_CHARS = 32;

/** The largest switcher avatar the page accepts. */
const ACCOUNT_AVATAR_MAX_BYTES = 1024 * 1024;

/** One account slot on this device, as `AccountSlotEntry` serializes it. */
export interface AccountSlotEntry {
  slot: string;
  /** The name on this device; `""` when unnamed. */
  label: string;
  displayName: string | null;
  /** `null` until an account exists in the slot. */
  accountId: string | null;
  hasAvatar: boolean;
  active: boolean;
  state: AccountSlotState;
  /** The failure code of the last open, or `null`. */
  lastFailure: string | null;
  lastActiveAtMs: number | null;
  /** Mobile: a routed wake arrived since the account was last open. */
  pushWaiting: boolean;
  /** This slot opens at the next start without showing the picker. */
  autoOpen: boolean;
  /** New activity the host knows without opening the slot's store. */
  unreadCount: number;
  /** The chosen mode for while the account is not in use. */
  whileInactive: WhileInactiveMode;
  /** Whether the account may run while not in use at all; an app password keeps it push-only. */
  inactiveEligible: boolean;
  /** Whether the app password seals it, which is why it only gets push notifications. */
  passwordSealed: boolean;
}

/** What `accounts_bind_ui` answers: the open slot and the session the page is bound to. */
export interface AccountBinding {
  slot: string;
  /** The bound session; `"0"` when the slot failed to open. */
  sessionId: string;
  /**
   * The slot's page-storage namespace (never-brick D03): 0, or higher once a purge of the
   * slot's old page storage could not finish and the slot moved to a fresh namespace.
   */
  storageEpoch: number;
}

const SESSION_ID_PATTERN = /^(?:0|[1-9][0-9]{0,19})$/;
const FAILURE_CODE_PATTERN = /^[a-z][a-z0-9_]{0,63}$/;
const CONTROL_CHARACTER = /\p{Cc}/u;

function assertSlot(value: unknown, field: string): asserts value is string {
  if (!isSlot(value)) throw new BridgeValidationError(`${field} is invalid`);
}

function assertLabel(value: unknown, field: string): asserts value is string {
  if (
    typeof value !== "string" ||
    [...value].length > ACCOUNT_LABEL_MAX_CHARS ||
    CONTROL_CHARACTER.test(value)
  ) {
    throw new BridgeValidationError(`${field} is invalid`);
  }
}

function optionalString(value: unknown, field: string): string | null {
  if (value !== null && typeof value !== "string") {
    throw new BridgeValidationError(`${field} is invalid`);
  }
  return value;
}

/** Parses one slot row; anything else is a validation error. */
export function parseAccountSlotEntry(value: unknown): AccountSlotEntry {
  const entry = record(value, "Account slot");
  exactKeys(
    entry,
    [
      "slot",
      "label",
      "displayName",
      "accountId",
      "hasAvatar",
      "active",
      "state",
      "lastFailure",
      "lastActiveAtMs",
      "pushWaiting",
      "autoOpen",
      "unreadCount",
      "whileInactive",
      "inactiveEligible",
      "passwordSealed",
    ],
    "Account slot",
  );
  assertSlot(entry.slot, "Account slot slot");
  assertLabel(entry.label, "Account slot label");
  const displayName = optionalString(entry.displayName, "Account slot displayName");
  if (entry.accountId !== null) assertScopedId(entry.accountId, "Account slot accountId");
  assertBoolean(entry.hasAvatar, "Account slot hasAvatar");
  assertBoolean(entry.active, "Account slot active");
  assertClosedValue(entry.state, ACCOUNT_SLOT_STATES, "Account slot state");
  if (entry.state === "setup" && entry.accountId !== null) {
    throw new BridgeValidationError("Account slot state is invalid");
  }
  const lastFailure = optionalString(entry.lastFailure, "Account slot lastFailure");
  if (lastFailure !== null && !FAILURE_CODE_PATTERN.test(lastFailure)) {
    throw new BridgeValidationError("Account slot lastFailure is invalid");
  }
  if (entry.lastActiveAtMs !== null) assertSafeCount(entry.lastActiveAtMs, "Account slot lastActiveAtMs");
  assertBoolean(entry.pushWaiting, "Account slot pushWaiting");
  assertBoolean(entry.autoOpen, "Account slot autoOpen");
  assertSafeCount(entry.unreadCount, "Account slot unreadCount", U32_MAX);
  assertClosedValue(entry.whileInactive, WHILE_INACTIVE_MODES, "Account slot whileInactive");
  assertBoolean(entry.inactiveEligible, "Account slot inactiveEligible");
  assertBoolean(entry.passwordSealed, "Account slot passwordSealed");
  return {
    slot: entry.slot,
    label: entry.label,
    displayName,
    accountId: entry.accountId,
    hasAvatar: entry.hasAvatar,
    active: entry.active,
    state: entry.state,
    lastFailure,
    lastActiveAtMs: entry.lastActiveAtMs,
    pushWaiting: entry.pushWaiting,
    autoOpen: entry.autoOpen,
    unreadCount: entry.unreadCount,
    whileInactive: entry.whileInactive,
    inactiveEligible: entry.inactiveEligible,
    passwordSealed: entry.passwordSealed,
  };
}

/** Parses `AccountSlotsResponse`: distinct slots, at most one of them open. */
export function parseAccountSlots(value: unknown): AccountSlotEntry[] {
  const response = record(value, "Account slots");
  exactKeys(response, ["accounts"], "Account slots");
  const accounts = array(response.accounts, "Account slots accounts").map(parseAccountSlotEntry);
  if (new Set(accounts.map((entry) => entry.slot)).size !== accounts.length) {
    throw new BridgeValidationError("Account slots accounts is invalid");
  }
  if (accounts.filter((entry) => entry.active).length > 1) {
    throw new BridgeValidationError("Account slots active is invalid");
  }
  if (accounts.filter((entry) => entry.autoOpen).length > 1) {
    throw new BridgeValidationError("Account slots autoOpen is invalid");
  }
  return accounts;
}

/** Parses `AccountBinding`; a root-scope failure answers no slot and session `"0"`. */
export function parseAccountBinding(value: unknown): AccountBinding {
  const binding = record(value, "Account binding");
  exactKeys(binding, ["slot", "sessionId", "storageEpoch"], "Account binding");
  const storageEpoch = binding.storageEpoch;
  if (typeof storageEpoch !== "number" || !Number.isInteger(storageEpoch) || storageEpoch < 0
    || storageEpoch > 0xffff_ffff) {
    throw new BridgeValidationError("Account binding storageEpoch is invalid");
  }
  if (binding.slot === "") {
    if (binding.sessionId !== "0") throw new BridgeValidationError("Account binding slot is invalid");
    return { slot: "", sessionId: "0", storageEpoch: 0 };
  }
  assertSlot(binding.slot, "Account binding slot");
  if (typeof binding.sessionId !== "string" || !SESSION_ID_PATTERN.test(binding.sessionId)) {
    throw new BridgeValidationError("Account binding sessionId is invalid");
  }
  return { slot: binding.slot, sessionId: binding.sessionId, storageEpoch };
}

/** Parses the switcher avatar: raw image bytes (an `ArrayBuffer`), or none. */
export function parseAccountAvatar(value: unknown): ArrayBuffer | null {
  if (value === null) return null;
  if (!(value instanceof ArrayBuffer) || value.byteLength > ACCOUNT_AVATAR_MAX_BYTES) {
    throw new BridgeValidationError("Account avatar is invalid");
  }
  return value.byteLength === 0 ? null : value;
}

/** The commands that answer nothing: the page reloads after them. */
function parseNothing(value: unknown, context: string): void {
  if (value !== null && value !== undefined) throw new BridgeValidationError(`${context} is invalid`);
}

/** `slot` as a command argument; anything that is not a slot never reaches the host. */
function slotArgument(slot: string): string {
  assertSlot(slot, "slot");
  return slot;
}

/** The page's first host call: waits for the open account and binds the page to it. */
export async function accountsBindUi(): Promise<AccountBinding> {
  return invoke<unknown>("accounts_bind_ui").then(parseAccountBinding);
}

/** Reads `slots` as the host's pending page-storage purge list. */
function parsePurgeSlots(value: unknown): string[] {
  if (!Array.isArray(value)) throw new BridgeValidationError("Storage purge list is invalid");
  return value.map((slot, index) => {
    assertSlot(slot, `Storage purge slot ${index}`);
    return slot;
  });
}

/** The slots whose page storage a wipe left behind; the page clears them before it binds. */
export async function webStoragePurgePending(): Promise<string[]> {
  return invoke<unknown>("web_storage_purge_pending").then(parsePurgeSlots);
}

/** Records that `slots` are cleared; the host keeps every id it is not told about. */
export async function webStoragePurgeAck(slots: readonly string[]): Promise<void> {
  const checked = slots.map((slot) => slotArgument(slot));
  return invoke<unknown>("web_storage_purge_ack", { slots: checked }).then((value) =>
    parseNothing(value, "Storage purge acknowledge"),
  );
}

/** The accounts on this device, from the registry only. */
export async function accountsList(): Promise<AccountSlotEntry[]> {
  return invoke<unknown>("accounts_list").then(parseAccountSlots);
}

/** Adds an empty account and switches to it; the page reloads into setup. */
export async function accountsAdd(): Promise<void> {
  return invoke<unknown>("accounts_add").then((value) => parseNothing(value, "Accounts add"));
}

/** Switches to `slot`; `force` ends a live call or share, or a running setup, first. */
export async function accountsSwitch(slot: string, force = false): Promise<void> {
  return invoke<unknown>("accounts_switch", { slot: slotArgument(slot), force }).then((value) =>
    parseNothing(value, "Accounts switch"),
  );
}

/** Names `slot` on this device; the host trims the label and refuses an invalid one. */
export async function accountsRename(slot: string, label: string): Promise<AccountSlotEntry[]> {
  return invoke<unknown>("accounts_rename", { slot: slotArgument(slot), label }).then(parseAccountSlots);
}

/**
 * Marks `slot` to open at the next start, or clears the mark. The host clears every other
 * slot's mark when one is set, and answers the new list.
 */
export async function accountsSetAutoOpen(
  slot: string,
  enabled: boolean,
): Promise<AccountSlotEntry[]> {
  return invoke<unknown>("accounts_set_auto_open", { slot: slotArgument(slot), enabled }).then(
    parseAccountSlots,
  );
}

/**
 * Records what `slot` does while it is not the one in use; the host restarts its runtime in the
 * new mode and answers the new list.
 */
export async function accountsSetWhileInactive(
  slot: string,
  mode: WhileInactiveMode,
): Promise<AccountSlotEntry[]> {
  assertClosedValue(mode, WHILE_INACTIVE_MODES, "Accounts while inactive");
  return invoke<unknown>("accounts_set_while_inactive", { slot: slotArgument(slot), mode }).then(
    parseAccountSlots,
  );
}

/** Records the open account's unread badge for the picker; the host keeps it in the registry. */
export async function accountsReportUnread(count: number): Promise<void> {
  assertSafeCount(count, "Accounts unread count", U32_MAX);
  return invoke<unknown>("accounts_report_unread", { count }).then((value) =>
    parseNothing(value, "Accounts report unread"),
  );
}

/**
 * Removes `slot` from this device; `force` removes it although its notifications could not be
 * turned off, and `discardOldData` also deletes the data Start fresh kept aside for it (without
 * it such a slot answers `account_remove_has_old_data`). Answers the remaining accounts, or
 * `null` when the open account was removed and the page reloads.
 */
export async function accountsRemove(
  slot: string,
  force = false,
  discardOldData = false,
): Promise<AccountSlotEntry[] | null> {
  return invoke<unknown>("accounts_remove", {
    slot: slotArgument(slot),
    force,
    discardOldData,
  }).then((value) =>
    value === null || value === undefined ? null : parseAccountSlots(value),
  );
}

/** The cached switcher avatar of `slot`, or `null`. */
export async function accountsAvatar(slot: string): Promise<ArrayBuffer | null> {
  return invoke<unknown>("accounts_avatar", { slot: slotArgument(slot) }).then(parseAccountAvatar);
}

function isAccountsPhase(value: unknown): value is AccountsPhase {
  return ACCOUNTS_PHASES.some((phase) => phase === value);
}

/** Hands on every well-formed `accounts-phase` event. */
export function listenForAccountsPhase(onPhase: (phase: AccountsPhase) => void): Promise<UnlistenFn> {
  return listen<unknown>(ACCOUNTS_PHASE_EVENT, (event) => {
    if (isAccountsPhase(event.payload)) onPhase(event.payload);
  });
}

/** What a routed wake tells the page: the slot to switch to and the local label to show. */
export interface AccountsPushWake {
  slot: string;
  label: string;
}

/** Parses `accounts-push-wake`; a malformed payload is ignored by the listener. */
export function parseAccountsPushWake(value: unknown): AccountsPushWake | null {
  try {
    const wake = record(value, "Push wake");
    exactKeys(wake, ["slot", "label"], "Push wake");
    assertSlot(wake.slot, "Push wake slot");
    assertLabel(wake.label, "Push wake label");
    return { slot: wake.slot, label: wake.label };
  } catch {
    return null;
  }
}

/** Hands on every well-formed `accounts-push-wake` event. */
export function listenForAccountsPushWake(
  onWake: (wake: AccountsPushWake) => void,
): Promise<UnlistenFn> {
  return listen<unknown>(ACCOUNTS_PUSH_WAKE_EVENT, (event) => {
    const wake = parseAccountsPushWake(event.payload);
    if (wake !== null) onWake(wake);
  });
}
