// Scoped-protocol bridge: the Space's AutoMod rules (2026-11-27), beside
// `scopedWordFilterBridge.ts`. Mirrors `scoped_automod` and
// `scoped_set_automod` in `src-tauri/src/scoped_automod_commands.rs`, whose
// state methods live in `src-tauri/src/state/scoped_automod.rs`.
//
// Links are judged after their host is normalised (punycode, case, `www.`,
// trailing dot): off, every link, only the listed domains, or every link but
// the listed domains. Mentions are distinct `@name` tokens; more than the
// limit needs `moderate_messages`. Repeated text and a burst over the rate
// hold the excess. A link or mention rule may block, which also refuses an
// honest send. The owner, Admins and the listed roles are exempt.

import { invoke } from "@tauri-apps/api/core";

import { BridgeValidationError } from "./commandErrors";

import {
  array,
  assertBoolean,
  assertClosedValue,
  assertNonEmptyString,
  assertSafeCount,
  assertScopedId,
  exactKeys,
  parseScopedOperationsResponse,
  record,
  type ScopedOperationsResponse,
} from "./scopedValidation";

/** How the link filter reads a message's links. */
export const SCOPED_AUTOMOD_LINK_MODES = ["off", "blockAll", "allow", "block"] as const;

export type ScopedAutoModLinkMode = (typeof SCOPED_AUTOMOD_LINK_MODES)[number];

/** What a link, mention or (always) spam violation does. */
export const SCOPED_AUTOMOD_ACTIONS = ["hold", "block"] as const;

export type ScopedAutoModAction = (typeof SCOPED_AUTOMOD_ACTIONS)[number];

/** The reasons a review row or a composer names. */
export const SCOPED_AUTOMOD_REASONS = ["link", "mentions", "repeat", "rate"] as const;

export type ScopedAutoModReason = (typeof SCOPED_AUTOMOD_REASONS)[number];

/** `AUTOMOD_DOMAIN_MAX`: at most 200 domains. */
export const SCOPED_AUTOMOD_MAX_DOMAINS = 200;
/** `AUTOMOD_EXEMPT_ROLES_MAX`: at most eight exempt roles. */
export const SCOPED_AUTOMOD_MAX_EXEMPT_ROLES = 8;
/** `AUTOMOD_MENTION_MAX`: the most distinct mentions a rule may cap. */
export const SCOPED_AUTOMOD_MAX_MENTIONS = 50;
/** `AUTOMOD_REPEAT_MAX`: the most copies the repeat rule counts. */
export const SCOPED_AUTOMOD_MAX_REPEAT = 20;
/** `AUTOMOD_REPEAT_WINDOW_MAX_SECONDS`: the longest repeat window. */
export const SCOPED_AUTOMOD_MAX_REPEAT_WINDOW_SECONDS = 300;
/** `AUTOMOD_RATE_MAX`: the most messages the rate rule counts. */
export const SCOPED_AUTOMOD_MAX_RATE = 100;

/** The whole AutoMod rule. */
export interface ScopedAutoModRule {
  linkMode: ScopedAutoModLinkMode;
  linkAction: ScopedAutoModAction;
  linkExemptRole: string | null;
  linkDomains: string[];
  mentionLimit: number;
  mentionAction: ScopedAutoModAction;
  repeatCount: number;
  repeatWindowSeconds: number;
  rateCount: number;
  exemptRoles: string[];
}

/** The Space's rule, and whether the local account holds `moderate_messages`. */
export interface ScopedAutoMod extends ScopedAutoModRule {
  canModerate: boolean;
}

function parseRule(
  value: unknown,
  name: string,
  extraKeys: string[] = [],
): ScopedAutoModRule {
  const rule = record(value, name);
  exactKeys(
    rule,
    [
      "linkMode",
      "linkAction",
      "linkExemptRole",
      "linkDomains",
      "mentionLimit",
      "mentionAction",
      "repeatCount",
      "repeatWindowSeconds",
      "rateCount",
      "exemptRoles",
      ...extraKeys,
    ],
    name,
  );
  assertClosedValue(rule.linkMode, SCOPED_AUTOMOD_LINK_MODES, `${name} linkMode`);
  assertClosedValue(rule.linkAction, SCOPED_AUTOMOD_ACTIONS, `${name} linkAction`);
  assertClosedValue(rule.mentionAction, SCOPED_AUTOMOD_ACTIONS, `${name} mentionAction`);
  if (rule.linkExemptRole !== null) assertScopedId(rule.linkExemptRole, `${name} linkExemptRole`);
  const linkDomains = array(rule.linkDomains, `${name} linkDomains`).map((domain) => {
    assertNonEmptyString(domain, `${name} linkDomain`);
    return domain;
  });
  const exemptRoles = array(rule.exemptRoles, `${name} exemptRoles`).map((role) => {
    assertScopedId(role, `${name} exemptRole`);
    return role;
  });
  for (const [field, limit] of [
    ["mentionLimit", SCOPED_AUTOMOD_MAX_MENTIONS],
    ["repeatCount", SCOPED_AUTOMOD_MAX_REPEAT],
    ["repeatWindowSeconds", SCOPED_AUTOMOD_MAX_REPEAT_WINDOW_SECONDS],
    ["rateCount", SCOPED_AUTOMOD_MAX_RATE],
  ] as const) {
    assertSafeCount(rule[field], `${name} ${field}`, limit);
  }
  if (
    linkDomains.length > SCOPED_AUTOMOD_MAX_DOMAINS ||
    exemptRoles.length > SCOPED_AUTOMOD_MAX_EXEMPT_ROLES
  ) {
    throw new BridgeValidationError(`${name} is invalid`);
  }
  return {
    linkMode: rule.linkMode,
    linkAction: rule.linkAction,
    linkExemptRole: rule.linkExemptRole,
    linkDomains,
    mentionLimit: Number(rule.mentionLimit),
    mentionAction: rule.mentionAction,
    repeatCount: Number(rule.repeatCount),
    repeatWindowSeconds: Number(rule.repeatWindowSeconds),
    rateCount: Number(rule.rateCount),
    exemptRoles,
  };
}

function parseScopedAutoMod(value: unknown): ScopedAutoMod {
  const response = record(value, "Scoped AutoMod response");
  const rule = parseRule(response, "Scoped AutoMod response", ["canModerate"]);
  assertBoolean(response.canModerate, "Scoped AutoMod response canModerate");
  return { ...rule, canModerate: response.canModerate };
}

/** Checks `rule` as the backend will, before invoking. */
function assertScopedAutoModRule(rule: ScopedAutoModRule): void {
  assertClosedValue(rule.linkMode, SCOPED_AUTOMOD_LINK_MODES, "linkMode");
  assertClosedValue(rule.linkAction, SCOPED_AUTOMOD_ACTIONS, "linkAction");
  assertClosedValue(rule.mentionAction, SCOPED_AUTOMOD_ACTIONS, "mentionAction");
  if (rule.linkExemptRole !== null) assertScopedId(rule.linkExemptRole, "linkExemptRole");
  if (
    rule.linkDomains.length > SCOPED_AUTOMOD_MAX_DOMAINS ||
    rule.linkDomains.some((domain) => domain.trim().length === 0) ||
    rule.exemptRoles.length > SCOPED_AUTOMOD_MAX_EXEMPT_ROLES
  ) {
    throw new BridgeValidationError("AutoMod rule is invalid");
  }
  for (const role of rule.exemptRoles) assertScopedId(role, "exemptRole");
  if (
    !Number.isInteger(rule.mentionLimit) ||
    rule.mentionLimit < 0 ||
    rule.mentionLimit > SCOPED_AUTOMOD_MAX_MENTIONS ||
    !Number.isInteger(rule.repeatCount) ||
    rule.repeatCount < 0 ||
    rule.repeatCount > SCOPED_AUTOMOD_MAX_REPEAT ||
    !Number.isInteger(rule.repeatWindowSeconds) ||
    rule.repeatWindowSeconds < 0 ||
    rule.repeatWindowSeconds > SCOPED_AUTOMOD_MAX_REPEAT_WINDOW_SECONDS ||
    !Number.isInteger(rule.rateCount) ||
    rule.rateCount < 0 ||
    rule.rateCount > SCOPED_AUTOMOD_MAX_RATE
  ) {
    throw new BridgeValidationError("AutoMod rule is invalid");
  }
  if (rule.repeatCount > 0 && rule.repeatWindowSeconds === 0) {
    throw new BridgeValidationError("AutoMod rule is invalid");
  }
}

/** The Space's AutoMod rule; needs membership. */
export async function scopedAutomod(spaceId: string): Promise<ScopedAutoMod> {
  assertScopedId(spaceId, "spaceId");
  return invoke<unknown>("scoped_automod", { spaceId }).then(parseScopedAutoMod);
}

/** Makes `rule` the Space's AutoMod rule, writing only what changes; needs `moderate_messages`. */
export async function scopedSetAutomod(
  spaceId: string,
  rule: ScopedAutoModRule,
): Promise<ScopedOperationsResponse> {
  assertScopedId(spaceId, "spaceId");
  assertScopedAutoModRule(rule);
  return invoke<unknown>("scoped_set_automod", {
    spaceId,
    rule: {
      linkMode: rule.linkMode,
      linkAction: rule.linkAction,
      linkExemptRole: rule.linkExemptRole,
      linkDomains: rule.linkDomains,
      mentionLimit: rule.mentionLimit,
      mentionAction: rule.mentionAction,
      repeatCount: rule.repeatCount,
      repeatWindowSeconds: rule.repeatWindowSeconds,
      rateCount: rule.rateCount,
      exemptRoles: rule.exemptRoles,
    },
  }).then(parseScopedOperationsResponse);
}
