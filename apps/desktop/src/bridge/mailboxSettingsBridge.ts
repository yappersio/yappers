import { BridgeValidationError } from "./commandErrors";
// Mailbox settings bridge (plan slice M07i, owner decision 58): which
// mailbox the account's HubCard names, so friends and Space members reach
// this account while it is offline. Mirrors the three Tauri commands
// registered from `src-tauri/src/mailbox_commands.rs`, whose state methods
// and DTOs live in `src-tauri/src/state/mailbox_settings.rs`:
// `mailbox_settings`, `set_mailbox_settings`, `test_mailbox`.
//
// A custom mailbox crosses in the Hub-owned route file's own shape
// (`hub_mailbox::MailboxRouteFile`, snake_case keys), exactly as a mailbox
// operator hands it out and as `hub-mailbox --write-client-config` writes
// it; everything else is camelCase like every other DTO.

import { invoke } from "@tauri-apps/api/core";

import {
  array,
  assertBoolean,
  assertClosedValue,
  assertSafeCount,
  exactKeys,
  record,
} from "./scopedValidation";

export const MAILBOX_CHOICES = ["operator", "this_device", "custom"] as const;

export type MailboxChoice = (typeof MAILBOX_CHOICES)[number];

/** Which mailbox the account's HubCard names; `other` is one none of the choices names, such as one another of the account's devices chose. */
export const MAILBOX_EFFECTIVE_KINDS = [
  "operator",
  "this_device",
  "custom",
  "other",
] as const;

export type MailboxEffectiveKind = (typeof MAILBOX_EFFECTIVE_KINDS)[number];

/**
 * Why the card names another mailbox than the chosen one (`MailboxFallbackReason` in
 * `state/mailbox_settings.rs`). `waits_for_network`: the choice is saved and the next network
 * start moves the card. `changed_elsewhere`: the card named the chosen mailbox and was moved to
 * another after that, so another device of the account chose more recently.
 */
export const MAILBOX_FALLBACK_REASONS = [
  "operator_unavailable",
  "rotation_in_grace",
  "mailbox_not_adopted",
  "waits_for_network",
  "changed_elsewhere",
] as const;

export type MailboxFallbackReason = (typeof MAILBOX_FALLBACK_REASONS)[number];

/** The stable codes `set_mailbox_settings` refuses a change with (`commands.rs`). */
export type MailboxSettingsErrorCode =
  | "mailbox_route_invalid"
  | "mailbox_rotation_in_grace"
  | "mailbox_unreachable"
  | "mailbox_not_a_mailbox"
  | "mailbox_settings_unavailable";

export const MAILBOX_TEST_ERRORS = [
  "invalid_route",
  "unreachable",
  "not_a_mailbox",
  "unavailable",
] as const;

export type MailboxTestError = (typeof MAILBOX_TEST_ERRORS)[number];

/** One mailbox test: answered after `connectMs` (a throwaway connection's whole setup, never a bare round trip), or refused with `error`. */
export type MailboxTestResult =
  | { ok: true; connectMs: number; error: null }
  | { ok: false; connectMs: null; error: MailboxTestError; code?: string };

/** One mailbox route file: the mailbox's endpoint id and its address hints. */
export interface MailboxRoute {
  endpoint_id: string;
  direct_addresses: string[];
  relay_urls: string[];
}

export interface MailboxSettings {
  choice: MailboxChoice;
  /** The custom mailbox's route while it is the choice. */
  customRoute: MailboxRoute | null;
  operatorAvailable: boolean;
  effective: MailboxEffectiveKind | null;
  /** The mailbox the card names, as 64 lowercase hex. */
  effectiveEndpointId: string | null;
  fallbackReason: MailboxFallbackReason | null;
  /** When the grace of the card's latest mailbox rotation ends, while it lasts. */
  graceEndsAtMs: number | null;
}

export type MailboxSettingInput =
  | { choice: "operator" }
  | { choice: "this_device" }
  | { choice: "custom"; route: MailboxRoute };

const ENDPOINT_ID_PATTERN = /^[0-9a-f]{64}$/u;

function assertEndpointId(value: unknown, field: string): asserts value is string {
  if (typeof value !== "string" || !ENDPOINT_ID_PATTERN.test(value)) {
    throw new BridgeValidationError(`${field} is invalid`);
  }
}

function assertOptionalEndpointId(
  value: unknown,
  field: string,
): asserts value is string | null {
  if (value !== null) assertEndpointId(value, field);
}

function assertOptionalClosedValue<Value extends string>(
  value: unknown,
  allowed: readonly Value[],
  field: string,
): asserts value is Value | null {
  if (value !== null) assertClosedValue(value, allowed, field);
}

function assertOptionalSafeCount(value: unknown, field: string): asserts value is number | null {
  if (value !== null) assertSafeCount(value, field);
}

function stringList(value: unknown, field: string): string[] {
  return array(value, field).map((entry) => {
    if (typeof entry !== "string" || entry.length === 0) {
      throw new BridgeValidationError(`${field} is invalid`);
    }
    return entry;
  });
}

/** A route in the route file's exact shape: every key present, none other, the endpoint id 64 lowercase hex and each hint a non-empty string. The backend checks the hints themselves. */
export function parseMailboxRoute(value: unknown, field: string): MailboxRoute {
  const route = record(value, field);
  exactKeys(route, ["endpoint_id", "direct_addresses", "relay_urls"], field);
  assertEndpointId(route.endpoint_id, `${field} endpoint_id`);
  return {
    endpoint_id: route.endpoint_id,
    direct_addresses: stringList(route.direct_addresses, `${field} direct_addresses`),
    relay_urls: stringList(route.relay_urls, `${field} relay_urls`),
  };
}

export function parseMailboxSettings(value: unknown): MailboxSettings {
  const context = "Mailbox settings response";
  const settings = record(value, context);
  exactKeys(
    settings,
    [
      "choice",
      "customRoute",
      "operatorAvailable",
      "effective",
      "effectiveEndpointId",
      "fallbackReason",
      "graceEndsAtMs",
    ],
    context,
  );
  assertClosedValue(settings.choice, MAILBOX_CHOICES, `${context} choice`);
  const customRoute =
    settings.customRoute === null
      ? null
      : parseMailboxRoute(settings.customRoute, `${context} customRoute`);
  if ((settings.choice === "custom") !== (customRoute !== null)) {
    throw new BridgeValidationError(`${context} customRoute is invalid`);
  }
  assertBoolean(settings.operatorAvailable, `${context} operatorAvailable`);
  assertOptionalClosedValue(settings.effective, MAILBOX_EFFECTIVE_KINDS, `${context} effective`);
  assertOptionalEndpointId(settings.effectiveEndpointId, `${context} effectiveEndpointId`);
  if ((settings.effective === null) !== (settings.effectiveEndpointId === null)) {
    throw new BridgeValidationError(`${context} effective is invalid`);
  }
  assertOptionalClosedValue(
    settings.fallbackReason,
    MAILBOX_FALLBACK_REASONS,
    `${context} fallbackReason`,
  );
  assertOptionalSafeCount(settings.graceEndsAtMs, `${context} graceEndsAtMs`);
  return {
    choice: settings.choice,
    customRoute,
    operatorAvailable: settings.operatorAvailable,
    effective: settings.effective,
    effectiveEndpointId: settings.effectiveEndpointId,
    fallbackReason: settings.fallbackReason,
    graceEndsAtMs: settings.graceEndsAtMs,
  };
}

function parseMailboxTestResult(value: unknown): MailboxTestResult {
  const context = "Mailbox test response";
  const result = record(value, context);
  exactKeys(result, ["ok", "connectMs", "error"], context);
  assertBoolean(result.ok, `${context} ok`);
  if (result.ok) {
    assertSafeCount(result.connectMs, `${context} connectMs`);
    if (result.error !== null) throw new BridgeValidationError(`${context} error is invalid`);
    return { ok: true, connectMs: result.connectMs, error: null };
  }
  if (result.connectMs !== null) throw new BridgeValidationError(`${context} connectMs is invalid`);
  assertClosedValue(result.error, MAILBOX_TEST_ERRORS, `${context} error`);
  return { ok: false, connectMs: null, error: result.error };
}

/** `input` as the backend takes it: checked, and copied down to its choice's own keys. */
function mailboxSettingArgument(input: MailboxSettingInput): MailboxSettingInput {
  switch (input.choice) {
    case "operator":
    case "this_device":
      return { choice: input.choice };
    case "custom":
      return { choice: "custom", route: parseMailboxRoute({ ...input.route }, "route") };
  }
}

export async function getMailboxSettings(): Promise<MailboxSettings> {
  return invoke<unknown>("mailbox_settings").then(parseMailboxSettings);
}

/** Persists and applies a mailbox choice; a refusal rejects with the backend's `{ code }` (see {@link MailboxSettingsErrorCode}). */
export async function setMailboxSettings(input: MailboxSettingInput): Promise<MailboxSettings> {
  const settings = mailboxSettingArgument(input);
  return invoke<unknown>("set_mailbox_settings", { settings }).then(parseMailboxSettings);
}

/** Probes one mailbox route on its own; a route this network cannot use answers `invalid_route` without probing anything. */
export async function testMailbox(route: MailboxRoute): Promise<MailboxTestResult> {
  const checked = parseMailboxRoute({ ...route }, "route");
  return invoke<unknown>("test_mailbox", { route: checked }).then(parseMailboxTestResult);
}
