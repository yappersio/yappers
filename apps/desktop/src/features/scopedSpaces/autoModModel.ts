// The pure rules of the AutoMod editor (2026-11-27): what a domain may be and how it is typed, the
// edits a rule takes, and whether it differs from the saved rule. No React, no store, no bridge
// calls, so every rule is a table the tests walk.

import {
  SCOPED_AUTOMOD_MAX_DOMAINS,
  SCOPED_AUTOMOD_MAX_EXEMPT_ROLES,
  SCOPED_AUTOMOD_MAX_MENTIONS,
  SCOPED_AUTOMOD_MAX_RATE,
  SCOPED_AUTOMOD_MAX_REPEAT,
  SCOPED_AUTOMOD_MAX_REPEAT_WINDOW_SECONDS,
  type ScopedAutoMod,
  type ScopedAutoModRule,
} from "../../bridge/scopedAutoModBridge";

/** The rule a read states (the permission it was read with is not part of it). */
export function ruleOf(automod: ScopedAutoMod): ScopedAutoModRule {
  const { canModerate: _canModerate, ...rule } = automod;
  return rule;
}

/** A typed domain as the reader compares it, or `null` when it is not a host. */
export function normalizeDomainInput(text: string): string | null {
  const value = text.trim();
  if (value.length === 0) return null;
  let url: URL;
  try {
    url = new URL(value.includes("://") ? value : `http://${value}`);
  } catch {
    return null;
  }
  let host = url.hostname.toLowerCase().replace(/\.+$/u, "");
  if (host.startsWith("www.")) host = host.slice(4);
  if (
    host.length === 0 ||
    !host.includes(".") ||
    new TextEncoder().encode(host).length > 253 ||
    !/^[a-z0-9.-]+$/u.test(host) ||
    host.includes("..") ||
    host.startsWith(".") ||
    host.endsWith(".")
  ) {
    return null;
  }
  return host;
}

export type DomainProblem = "empty" | "invalid" | "duplicate" | "limit";

/** Why a typed domain cannot join the list, else `null`. */
export function domainProblem(
  input: string,
  rule: ScopedAutoModRule,
): DomainProblem | null {
  if (input.trim().length === 0) return "empty";
  const domain = normalizeDomainInput(input);
  if (domain === null) return "invalid";
  if (rule.linkDomains.includes(domain)) return "duplicate";
  if (rule.linkDomains.length >= SCOPED_AUTOMOD_MAX_DOMAINS) return "limit";
  return null;
}

export interface DomainAddOutcome {
  rule: ScopedAutoModRule;
  added: number;
  failures: { label: string; problem: DomainProblem }[];
}

/** Adds each typed domain that is valid, new and inside the bound; the rest are named with why. */
export function addDomains(rule: ScopedAutoModRule, input: string): DomainAddOutcome {
  const labels = input
    .split(/[,;\s]+/u)
    .map((label) => label.trim())
    .filter((label) => label.length > 0);
  const domains = [...rule.linkDomains];
  const failures: DomainAddOutcome["failures"] = [];
  let added = 0;
  for (const label of labels) {
    const domain = normalizeDomainInput(label);
    if (domain === null) {
      failures.push({ label, problem: "invalid" });
    } else if (domains.includes(domain)) {
      failures.push({ label, problem: "duplicate" });
    } else if (domains.length >= SCOPED_AUTOMOD_MAX_DOMAINS) {
      failures.push({ label, problem: "limit" });
    } else {
      domains.push(domain);
      added += 1;
    }
  }
  domains.sort();
  return { rule: { ...rule, linkDomains: domains }, added, failures };
}

export function removeDomain(rule: ScopedAutoModRule, domain: string): ScopedAutoModRule {
  return { ...rule, linkDomains: rule.linkDomains.filter((item) => item !== domain) };
}

/** `rule` with `role` exempt beside the others, or without it. */
export function withExemptRole(
  rule: ScopedAutoModRule,
  roleId: string,
  exempt: boolean,
): ScopedAutoModRule {
  const others = rule.exemptRoles.filter((role) => role !== roleId);
  const exemptRoles = exempt && others.length < SCOPED_AUTOMOD_MAX_EXEMPT_ROLES
    ? [...others, roleId].sort()
    : others;
  return { ...rule, exemptRoles };
}

/** Whether the draft differs from what the Space has saved. */
export function sameRule(left: ScopedAutoModRule, right: ScopedAutoModRule): boolean {
  return (
    left.linkMode === right.linkMode &&
    left.linkAction === right.linkAction &&
    left.linkExemptRole === right.linkExemptRole &&
    left.linkDomains.length === right.linkDomains.length &&
    left.linkDomains.every((domain, index) => domain === right.linkDomains[index]) &&
    left.mentionLimit === right.mentionLimit &&
    left.mentionAction === right.mentionAction &&
    left.repeatCount === right.repeatCount &&
    left.repeatWindowSeconds === right.repeatWindowSeconds &&
    left.rateCount === right.rateCount &&
    left.exemptRoles.length === right.exemptRoles.length &&
    left.exemptRoles.every((role, index) => role === right.exemptRoles[index])
  );
}

/** Whether every number the rule carries is inside its bound and a repeat rule has a window. */
export function ruleValid(rule: ScopedAutoModRule): boolean {
  return (
    Number.isInteger(rule.mentionLimit) &&
    rule.mentionLimit >= 0 &&
    rule.mentionLimit <= SCOPED_AUTOMOD_MAX_MENTIONS &&
    Number.isInteger(rule.repeatCount) &&
    rule.repeatCount >= 0 &&
    rule.repeatCount <= SCOPED_AUTOMOD_MAX_REPEAT &&
    Number.isInteger(rule.repeatWindowSeconds) &&
    rule.repeatWindowSeconds >= 0 &&
    rule.repeatWindowSeconds <= SCOPED_AUTOMOD_MAX_REPEAT_WINDOW_SECONDS &&
    (rule.repeatCount === 0 || rule.repeatWindowSeconds > 0) &&
    Number.isInteger(rule.rateCount) &&
    rule.rateCount >= 0 &&
    rule.rateCount <= SCOPED_AUTOMOD_MAX_RATE &&
    rule.linkDomains.length <= SCOPED_AUTOMOD_MAX_DOMAINS &&
    rule.exemptRoles.length <= SCOPED_AUTOMOD_MAX_EXEMPT_ROLES
  );
}
