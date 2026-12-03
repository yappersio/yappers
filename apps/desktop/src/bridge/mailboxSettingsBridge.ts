import { invoke } from "@tauri-apps/api/core";
import { BridgeValidationError } from "./commandErrors";
import type { Locale } from "../i18n/locale";
import {
  array,
  assertBoolean,
  assertClosedValue,
  assertSafeCount,
  exactKeys,
  record,
} from "./scopedValidation";

export const MAILBOX_CHOICES = ["operator", "custom", "mixed"] as const;
export type MailboxChoice = (typeof MAILBOX_CHOICES)[number];
export const MAILBOX_TEST_ERRORS = [
  "invalid_catalog", "unreachable", "not_a_mailbox", "unavailable",
] as const;
export type MailboxTestError = (typeof MAILBOX_TEST_ERRORS)[number];
export type MailboxTestResult =
  | { ok: true; connectMs: number; error: null }
  | { ok: false; connectMs: null; error: MailboxTestError; code?: string };

/** Explicit local authority plus the exact signed catalog body; hints never install a pin. */
export interface MailboxCatalogSource {
  storeId: number[];
  serviceKey: number[];
  catalogEntry: number[];
}
/** The proof of work a mailbox signup is solving, while it runs. */
export interface MailboxSignupProgress {
  bits: number;
  startedAt: number;
}
export interface MailboxSettings {
  accountId: string | null;
  canChange: boolean;
  pendingDevices: number;
  status: "missing_catalog" | "setup_pending" | "configured" | "unavailable";
  deliveryHealth: "unknown" | "healthy" | "degraded" | "unavailable";
  signup: MailboxSignupProgress | null;
  choice: MailboxChoice;
  customSources: MailboxCatalogSource[] | null;
  operatorAvailable: boolean;
  configuredStores: string[];
  unavailableStores: string[];
}
export type MailboxSettingInput =
  | { choice: "operator" }
  | { choice: "custom" | "mixed"; sources: MailboxCatalogSource[] };

function bytes(value: unknown, field: string, limit: number, exact = false): number[] {
  const values = array(value, field);
  if (values.length > limit || (exact && values.length !== limit)) {
    throw new BridgeValidationError(`${field} length is invalid`);
  }
  return values.map((entry) => {
    if (typeof entry !== "number" || !Number.isInteger(entry) || entry < 0 || entry > 255) {
      throw new BridgeValidationError(`${field} byte is invalid`);
    }
    return entry;
  });
}
/** Shape checks preserve unknown signed bytes for destination-scoped native validation. */
export function parseMailboxSource(value: unknown, field: string): MailboxCatalogSource {
  const source = record(value, field);
  exactKeys(source, ["storeId", "serviceKey", "catalogEntry"], field);
  return {
    storeId: bytes(source.storeId, `${field} storeId`, 16, true),
    serviceKey: bytes(source.serviceKey, `${field} serviceKey`, 32, true),
    catalogEntry: bytes(source.catalogEntry, `${field} catalogEntry`, 2362),
  };
}
export function parseMailboxSources(value: unknown, field: string): MailboxCatalogSource[] {
  const sources = array(value, field);
  if (sources.length > 64) {
    throw new BridgeValidationError(`${field} exceeds 64 services`);
  }
  return sources.map((source) => parseMailboxSource(source, field));
}
function storeIds(value: unknown, field: string): string[] {
  const ids = array(value, field);
  if (ids.length > 64) {
    throw new BridgeValidationError(`${field} exceeds 64 services`);
  }
  return ids.map((id) => {
    if (typeof id !== "string" || !/^[0-9a-f]{32}$/u.test(id)) {
      throw new BridgeValidationError(`${field} is invalid`);
    }
    return id;
  });
}
export function parseMailboxSettings(value: unknown): MailboxSettings {
  const settings = record(value, "Mailbox settings");
  exactKeys(settings, [
    "status", "deliveryHealth", "signup", "choice", "customSources", "operatorAvailable", "configuredStores", "unavailableStores", "accountId", "canChange", "pendingDevices",
  ], "Mailbox settings");
  assertClosedValue(settings.choice, MAILBOX_CHOICES, "Mailbox choice");
  assertClosedValue(settings.status, ["missing_catalog", "setup_pending", "configured", "unavailable"] as const, "Mailbox configuration status");
  assertClosedValue(settings.deliveryHealth, ["unknown", "healthy", "degraded", "unavailable"] as const, "Mailbox delivery health");
  assertBoolean(settings.operatorAvailable, "Operator configuration availability");
  assertSafeCount(settings.pendingDevices, "Pending mailbox devices");
  const signup = settings.signup === null
    ? null
    : parseMailboxSignup(settings.signup);
  const customSources = settings.customSources === null
    ? null
    : parseMailboxSources(settings.customSources, "Custom sources");
  if ((settings.choice !== "operator") !== (customSources !== null)) {
    throw new BridgeValidationError("Custom configuration does not match choice");
  }
  return {
    accountId: settings.accountId === null ? null : accountId(settings.accountId),
    canChange: boolean(settings.canChange),
    pendingDevices: settings.pendingDevices,
    status: settings.status,
    deliveryHealth: settings.deliveryHealth,
    signup,
    choice: settings.choice,
    customSources,
    operatorAvailable: settings.operatorAvailable,
    configuredStores: storeIds(settings.configuredStores, "Configured services"),
    unavailableStores: storeIds(settings.unavailableStores, "Unavailable services"),
  };
}

function parseMailboxSignup(value: unknown): MailboxSignupProgress {
  const signup = record(value, "Mailbox signup");
  exactKeys(signup, ["bits", "startedAt"], "Mailbox signup");
  assertSafeCount(signup.bits, "Mailbox signup bits");
  assertSafeCount(signup.startedAt, "Mailbox signup start");
  if (signup.bits > 63) throw new BridgeValidationError("Mailbox signup bits are invalid");
  return { bits: signup.bits, startedAt: signup.startedAt };
}
function accountId(value: unknown): string {
  if (typeof value !== "string" || !/^[0-9a-f]{64}$/u.test(value)) throw new BridgeValidationError("Mailbox account ID is invalid");
  return value;
}
function boolean(value: unknown): boolean { assertBoolean(value, "Mailbox main device"); return value; }

export interface MailboxCheck {
  store: string;
  passed: number;
  reason: "account_not_allowed" | "full" | "identity" | "check_failed" | "check_too_soon" | null;
  checkedAt: number;
}
export function parseMailboxChecks(value: unknown): MailboxCheck[] {
  const reports = array(value, "Mailbox checks");
  if (reports.length < 1 || reports.length > 2) throw new BridgeValidationError("Mailbox check count is invalid");
  return reports.map(value => {
    const row = record(value, "Mailbox check");
    exactKeys(row, ["store", "passed", "reason", "checked_at"], "Mailbox check");
    assertSafeCount(row.passed, "Passed mailbox checks");
    assertSafeCount(row.checked_at, "Mailbox check time");
    if (row.passed > 63) throw new BridgeValidationError("Passed mailbox check bits are invalid");
    if (row.reason !== null) assertClosedValue(row.reason, ["account_not_allowed", "full", "identity", "check_failed", "check_too_soon"] as const, "Mailbox check reason");
    return { store: bytes(row.store, "Mailbox check store", 16, true).map(byte => byte.toString(16).padStart(2, "0")).join(""),
      passed: row.passed, reason: row.reason, checkedAt: row.checked_at };
  });
}
export async function checkMailboxChange(settings: MailboxSettingInput): Promise<MailboxCheck[]> {
  return invoke<unknown>("check_mailbox_change", { settings }).then(parseMailboxChecks);
}
export async function confirmMailboxChange(settings: MailboxSettingInput, confirmation: string, language: Locale): Promise<MailboxSettings> {
  return invoke<unknown>("confirm_mailbox_change", { settings, confirmation, language }).then(parseMailboxSettings);
}
function parseMailboxTestResult(value: unknown): MailboxTestResult {
  const result = record(value, "Mailbox probe");
  exactKeys(result, ["ok", "connectMs", "error"], "Mailbox probe");
  assertBoolean(result.ok, "Mailbox probe ok");
  if (result.ok) {
    assertSafeCount(result.connectMs, "Mailbox probe duration");
    if (result.error !== null) {
      throw new BridgeValidationError("Mailbox probe error is invalid");
    }
    return { ok: true, connectMs: result.connectMs, error: null };
  }
  if (result.connectMs !== null) {
    throw new BridgeValidationError("Mailbox probe duration is invalid");
  }
  assertClosedValue(result.error, MAILBOX_TEST_ERRORS, "Mailbox probe error");
  return { ok: false, connectMs: null, error: result.error };
}
export async function getMailboxSettings(): Promise<MailboxSettings> {
  return invoke<unknown>("mailbox_settings").then(parseMailboxSettings);
}
export async function setMailboxSettings(input: MailboxSettingInput): Promise<MailboxSettings> {
  const settings = input.choice === "operator"
    ? { choice: input.choice }
    : { choice: input.choice, sources: parseMailboxSources(input.sources, "Custom sources") };
  return invoke<unknown>("set_mailbox_settings", { settings }).then(parseMailboxSettings);
}
export async function testMailbox(source: MailboxCatalogSource): Promise<MailboxTestResult> {
  return invoke<unknown>("test_mailbox", {
    source: parseMailboxSource(source, "Mailbox source"),
  }).then(parseMailboxTestResult);
}
