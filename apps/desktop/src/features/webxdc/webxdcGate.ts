// Where a mini app open stops before the app loads (2026-11-23): the first open on this device asks
// the one-time safety question, a new bundle asks for trust, and anything already trusted opens.
// A Yapp that declares permissions (2026-11-29) is then asked about each one it never had an answer
// for. Pure so the store keeps one shared path and the rules stay testable without a rendered dialog.

import type { YappPermission, YappPermissions } from "../../bridge/webxdcBridge";

export interface WebxdcGateFacts {
  /** The one-time introduction was already confirmed for this account on this device. */
  introAccepted: boolean;
  /** This bundle's content hash is trusted by this account. */
  trusted: boolean;
  /** A different hash of an app with this name was trusted before. */
  changed: boolean;
  /** The app came from the signed catalog (App info's source knows it). */
  official: boolean;
}

export type WebxdcGateDecision =
  | { kind: "intro" }
  | { kind: "trust"; changed: boolean; official: boolean }
  | { kind: "open" };

export const WEBXDC_STORAGE_HOST_MAX_BYTES = 5 * 1024 * 1024;

export interface WebxdcQuotaAsk {
  previousBytes: number;
  nowBytes: number;
}

/** Whether a declared quota needs the person's answer on this open. */
export function decideWebxdcQuota(
  declaredBytes: number | null,
  grantedBytes: number,
  hostMaxBytes = WEBXDC_STORAGE_HOST_MAX_BYTES,
): WebxdcQuotaAsk | null {
  if (declaredBytes === null) return null;
  const effective = Math.min(declaredBytes, hostMaxBytes);
  return effective > grantedBytes
    ? { previousBytes: grantedBytes, nowBytes: effective }
    : null;
}

/** The first gate that still has to be answered, in the order the person meets them. */
export function decideWebxdcGate(facts: WebxdcGateFacts): WebxdcGateDecision {
  if (!facts.introAccepted) return { kind: "intro" };
  if (!facts.trusted) return { kind: "trust", changed: facts.changed, official: facts.official };
  return { kind: "open" };
}

/**
 * The introduction's confirmation word: the catalog's own phrase, trimmed and compared without
 * case by the locale's rules (Turkish "ANLADIM" lowercases to "anladım", not "anladim").
 */
export function webxdcPhraseMatches(typed: string, expected: string, locale: string): boolean {
  return typed.trim().toLocaleLowerCase(locale) === expected.trim().toLocaleLowerCase(locale);
}

/**
 * The permissions the open gate still asks about: the ones the manifest declares that were never
 * answered for this Yapp on this device. A permission blocked by the Settings switch (`off`) is
 * never asked; the trust card shows it as blocked instead. An answer, yes or no, is never asked
 * again: App info changes it.
 */
export function permissionsToAsk(
  declared: readonly YappPermission[],
  state: YappPermissions,
): YappPermission[] {
  return declared.filter((permission) => state[permission] === "prompt");
}
