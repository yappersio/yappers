import { describe, expect, it } from "vitest";

import type { ScopedAutoModRule } from "../../bridge/scopedAutoModBridge";

import {
  addDomains,
  domainProblem,
  normalizeDomainInput,
  removeDomain,
  ruleValid,
  sameRule,
  withExemptRole,
} from "./autoModModel";

const ROLE = "a".repeat(64);
const OTHER = "b".repeat(64);

function rule(overrides: Partial<ScopedAutoModRule> = {}): ScopedAutoModRule {
  return {
    linkMode: "allow",
    linkAction: "block",
    linkExemptRole: null,
    linkDomains: ["example.com"],
    mentionLimit: 5,
    mentionAction: "hold",
    repeatCount: 3,
    repeatWindowSeconds: 30,
    rateCount: 7,
    exemptRoles: [ROLE],
    ...overrides,
  };
}

describe("a domain typed into AutoMod", () => {
  it("is normalised like the reader compares it", () => {
    expect(normalizeDomainInput(" WWW.Example.COM. ")).toBe("example.com");
    expect(normalizeDomainInput("https://B\u00fccher.de/path")).toBe("xn--bcher-kva.de");
    expect(normalizeDomainInput("not a host")).toBeNull();
    expect(normalizeDomainInput("https://")).toBeNull();
  });

  it("names why it cannot join the list", () => {
    expect(domainProblem("", rule())).toBe("empty");
    expect(domainProblem("not a host", rule())).toBe("invalid");
    expect(domainProblem("example.com", rule())).toBe("duplicate");
    expect(domainProblem("other.test", rule({ linkDomains: Array(200).fill("a.test") }))).toBe(
      "limit",
    );
  });

  it("adds every valid new domain, sorted, and names only the rest", () => {
    const result = addDomains(rule(), "other.test, example.com, not a host");
    expect(result.rule.linkDomains).toEqual(["example.com", "other.test"]);
    expect(result.added).toBe(1);
    expect(result.failures).toEqual([
      { label: "example.com", problem: "duplicate" },
      { label: "not", problem: "invalid" },
      { label: "a", problem: "invalid" },
      { label: "host", problem: "invalid" },
    ]);
    expect(removeDomain(result.rule, "example.com").linkDomains).toEqual(["other.test"]);
  });
});

describe("the AutoMod draft", () => {
  it("keeps exempt roles unique, sorted and inside their bound", () => {
    expect(withExemptRole(rule(), OTHER, true).exemptRoles).toEqual([ROLE, OTHER].sort());
    expect(withExemptRole(rule(), ROLE, false).exemptRoles).toEqual([]);
    const full = rule({ exemptRoles: Array(8).fill(ROLE).map((role, index) => `${index}${role.slice(1)}`) });
    expect(withExemptRole(full, OTHER, true).exemptRoles).toHaveLength(8);
  });

  it("compares like a saved rule and refuses a repeat rule with no window", () => {
    expect(sameRule(rule(), rule())).toBe(true);
    expect(sameRule(rule(), rule({ rateCount: 8 }))).toBe(false);
    expect(ruleValid(rule())).toBe(true);
    expect(ruleValid(rule({ repeatWindowSeconds: 0 }))).toBe(false);
    expect(ruleValid(rule({ mentionLimit: 51 }))).toBe(false);
    expect(ruleValid(rule({ rateCount: 101 }))).toBe(false);
  });
});
