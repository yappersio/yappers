// Relay settings bridge (plan slice N1): the default relays, or one to three
// relays the user runs, with the default relays as an automatic fallback.
// Mirrors the three Tauri commands registered from
// `src-tauri/src/relay_commands.rs`, whose state methods and DTOs live in
// `src-tauri/src/state/relay_settings.rs` -- `relay_settings`,
// `set_relay_settings`, `test_relay` -- and the `relay-status-changed`
// event the same module sends.

import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";

import {
  array,
  assertBoolean,
  assertClosedValue,
  assertSafeCount,
  exactKeys,
  record,
} from "./scopedValidation";

export const RELAY_CHOICES = ["default", "custom"] as const;

export type RelayChoice = (typeof RELAY_CHOICES)[number];

/** The most custom relays one device names (`MAX_CUSTOM_RELAYS` in `hub-net`). */
export const MAX_CUSTOM_RELAYS = 3;

/** What the account endpoint's relays do (`RelayRouteStatus` in `hub-net`). */
export const RELAY_STATUS_KINDS = [
  "off",
  "default",
  "custom_connecting",
  "custom",
  "fallback_connecting",
  "fallen_back",
] as const;

export type RelayStatusKind = (typeof RELAY_STATUS_KINDS)[number];

/** The kinds that name the connected home relay. */
const RELAY_STATUS_KINDS_WITH_HOME: readonly RelayStatusKind[] = ["custom", "fallen_back"];

export const RELAY_NOTICES = ["fell_back", "recovered"] as const;

export type RelayNotice = (typeof RELAY_NOTICES)[number];

export const RELAY_TEST_ERRORS = ["invalid_url", "unreachable", "unavailable"] as const;

export type RelayTestError = (typeof RELAY_TEST_ERRORS)[number];

/** The stable codes `set_relay_settings` refuses a choice with (`commands.rs`). */
export type RelaySettingsErrorCode =
  | "relay_urls_empty"
  | "relay_urls_too_many"
  | "relay_url_invalid"
  | "relay_url_scheme"
  | "relay_url_too_long"
  | "relay_url_duplicate"
  | "relay_settings_unavailable";

export const RELAY_STATUS_CHANGED_EVENT = "relay-status-changed";

export interface RelayStatus {
  kind: RelayStatusKind;
  /** The connected home relay's URL, for `custom` and `fallen_back` only. */
  home: string | null;
  /** Grows with every change in the backend process: of two statuses, the one with the higher `seq` is newer, whichever way each came. */
  seq: number;
}

export interface RelaySettings {
  choice: RelayChoice;
  /** The custom relays, canonical, while they are the choice. */
  urls: string[];
  status: RelayStatus;
  /** `false` on the local-only network, which uses no relays. */
  applies: boolean;
}

export type RelaySettingInput = { choice: "default" } | { choice: "custom"; urls: string[] };

/** One relay test: connected after `connectMs` (a throwaway connection's whole setup, never a bare round trip), or refused with `error`. */
export type RelayTestResult =
  | { ok: true; connectMs: number; error: null }
  | { ok: false; connectMs: null; error: RelayTestError };

export interface RelayStatusEvent {
  status: RelayStatus;
  notice: RelayNotice | null;
}

/** A refused `set_relay_settings`: its code, and the refused URL's position when the code names one. */
export interface RelaySettingsRefusal {
  code: string;
  entry: number | null;
}

function nonEmptyString(value: unknown, field: string): string {
  if (typeof value !== "string" || value.length === 0) {
    throw new Error(`${field} is invalid`);
  }
  return value;
}

function stringList(value: unknown, field: string): string[] {
  return array(value, field).map((entry) => nonEmptyString(entry, field));
}

export function parseRelayStatus(value: unknown, field: string): RelayStatus {
  const status = record(value, field);
  exactKeys(status, ["kind", "home", "seq"], field);
  assertClosedValue(status.kind, RELAY_STATUS_KINDS, `${field} kind`);
  const hasHome = RELAY_STATUS_KINDS_WITH_HOME.includes(status.kind);
  const home = status.home === null ? null : nonEmptyString(status.home, `${field} home`);
  if (hasHome !== (home !== null)) {
    throw new Error(`${field} home is invalid`);
  }
  assertSafeCount(status.seq, `${field} seq`);
  return { kind: status.kind, home, seq: status.seq };
}

export function parseRelaySettings(value: unknown): RelaySettings {
  const context = "Relay settings response";
  const settings = record(value, context);
  exactKeys(settings, ["choice", "urls", "status", "applies"], context);
  assertClosedValue(settings.choice, RELAY_CHOICES, `${context} choice`);
  const urls = stringList(settings.urls, `${context} urls`);
  const urlsFit =
    settings.choice === "default"
      ? urls.length === 0
      : urls.length >= 1 && urls.length <= MAX_CUSTOM_RELAYS;
  if (!urlsFit) {
    throw new Error(`${context} urls are invalid`);
  }
  assertBoolean(settings.applies, `${context} applies`);
  return {
    choice: settings.choice,
    urls,
    status: parseRelayStatus(settings.status, `${context} status`),
    applies: settings.applies,
  };
}

function parseRelayTestResult(value: unknown): RelayTestResult {
  const context = "Relay test response";
  const result = record(value, context);
  exactKeys(result, ["ok", "connectMs", "error"], context);
  assertBoolean(result.ok, `${context} ok`);
  if (result.ok) {
    assertSafeCount(result.connectMs, `${context} connectMs`);
    if (result.error !== null) throw new Error(`${context} error is invalid`);
    return { ok: true, connectMs: result.connectMs, error: null };
  }
  if (result.connectMs !== null) throw new Error(`${context} connectMs is invalid`);
  assertClosedValue(result.error, RELAY_TEST_ERRORS, `${context} error`);
  return { ok: false, connectMs: null, error: result.error };
}

export function parseRelayStatusEvent(value: unknown): RelayStatusEvent {
  const context = "Relay status event";
  const event = record(value, context);
  exactKeys(event, ["status", "notice"], context);
  let notice: RelayNotice | null = null;
  if (event.notice !== null) {
    assertClosedValue(event.notice, RELAY_NOTICES, `${context} notice`);
    notice = event.notice;
  }
  return { status: parseRelayStatus(event.status, `${context} status`), notice };
}

/** `input` as the backend takes it: copied down to its choice's own keys, every URL a string. The backend checks the URL rules. */
function relaySettingArgument(input: RelaySettingInput): RelaySettingInput {
  switch (input.choice) {
    case "default":
      return { choice: "default" };
    case "custom":
      return {
        choice: "custom",
        urls: array(input.urls, "urls").map((url) => {
          if (typeof url !== "string") throw new Error("urls is invalid");
          return url;
        }),
      };
  }
}

/** The code and refused entry of a `set_relay_settings` rejection. */
export function relaySettingsRefusal(error: unknown): RelaySettingsRefusal {
  if (typeof error !== "object" || error === null || !("code" in error)) {
    return { code: "backend_unavailable", entry: null };
  }
  const { code, entry } = error as { code: unknown; entry?: unknown };
  return {
    code: String(code),
    entry: typeof entry === "number" && Number.isSafeInteger(entry) && entry >= 0 ? entry : null,
  };
}

export async function getRelaySettings(): Promise<RelaySettings> {
  return invoke<unknown>("relay_settings").then(parseRelaySettings);
}

/** Persists and applies a relay choice; a refusal rejects with the backend's `{ code, entry? }` (see {@link relaySettingsRefusal}). */
export async function setRelaySettings(input: RelaySettingInput): Promise<RelaySettings> {
  const settings = relaySettingArgument(input);
  return invoke<unknown>("set_relay_settings", { settings }).then(parseRelaySettings);
}

/** Probes one relay URL; a refused URL answers `invalid_url` without probing anything. */
export async function testRelay(url: string): Promise<RelayTestResult> {
  if (typeof url !== "string") throw new Error("url is invalid");
  return invoke<unknown>("test_relay", { url }).then(parseRelayTestResult);
}

/** Hands on every well-formed `relay-status-changed` event. */
export function listenForRelayStatus(
  onStatus: (event: RelayStatusEvent) => void,
): Promise<UnlistenFn> {
  return listen<unknown>(RELAY_STATUS_CHANGED_EVENT, (event) => {
    let parsed: RelayStatusEvent;
    try {
      parsed = parseRelayStatusEvent(event.payload);
    } catch {
      return;
    }
    onStatus(parsed);
  });
}
