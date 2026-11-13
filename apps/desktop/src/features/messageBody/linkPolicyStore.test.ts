import { describe, expect, it } from "vitest";

import {
  createLinkPolicyStore,
  DEFAULT_LINK_POLICY,
  isTrustedHost,
  LINK_POLICY_STORAGE_KEY,
  MAX_TRUSTED_HOSTS,
  MAX_TRUSTING_ACCOUNTS,
  parseLinkPolicy,
  readLinkPolicy,
} from "./linkPolicyStore";

const ALICE = "a".repeat(64);
const BOB = "b".repeat(64);

/** A storage that keeps strings, and can be made to refuse writes. */
function memoryStorage(initial: Record<string, string> = {}): Storage & { refuse: boolean } {
  const items = new Map(Object.entries(initial));
  const storage = {
    refuse: false,
    get length() {
      return items.size;
    },
    clear: () => items.clear(),
    getItem: (key: string) => items.get(key) ?? null,
    key: (index: number) => [...items.keys()][index] ?? null,
    removeItem: (key: string) => void items.delete(key),
    setItem(key: string, value: string) {
      if (storage.refuse) throw new Error("quota");
      items.set(key, value);
    },
  };
  return storage;
}

describe("the link policy document", () => {
  it("starts with no trusted site and no preview choice", () => {
    expect(DEFAULT_LINK_POLICY).toEqual({ version: 2, trusted: {} });
    expect(readLinkPolicy(null)).toBe(DEFAULT_LINK_POLICY);
    expect(readLinkPolicy(memoryStorage())).toBe(DEFAULT_LINK_POLICY);
  });

  it("reads back what it wrote", () => {
    const storage = memoryStorage();
    const store = createLinkPolicyStore(() => storage);
    store.getState().trustHost(ALICE, "example.com");
    const again = createLinkPolicyStore(() => storage);
    expect(again.getState().policy).toEqual({
      version: 2,
      trusted: { [ALICE]: ["example.com"] },
    });
  });

  it("drops the old preview fields from a version 1 document", () => {
    const storage = memoryStorage({
      [LINK_POLICY_STORAGE_KEY]: JSON.stringify({
        version: 1,
        previews: false,
        previewChoice: false,
        trusted: { [ALICE]: ["example.com"] },
      }),
    });
    expect(readLinkPolicy(storage)).toEqual({
      version: 2,
      trusted: { [ALICE]: ["example.com"] },
    });
    expect(JSON.parse(storage.getItem(LINK_POLICY_STORAGE_KEY)!)).toEqual({
      version: 2,
      trusted: { [ALICE]: ["example.com"] },
    });
  });

  it("is strict: an unknown key, a wrong type or a bad host spoils the whole document", () => {
    const good = { version: 2, trusted: { [ALICE]: ["example.com"] } };
    expect(parseLinkPolicy(good)).not.toBeNull();
    for (const bad of [
      null,
      [],
      { ...good, extra: 1 },
      { version: 2 },
      { version: 2, trusted: [] },
      { ...good, version: 3 },
      { ...good, trusted: { [ALICE]: "example.com" } },
      { ...good, trusted: { [ALICE]: [""] } },
      { ...good, trusted: { [ALICE]: ["Example.com"] } },
      { ...good, trusted: { [ALICE]: ["a b.example"] } },
      { ...good, trusted: { [ALICE]: ["user@example.com"] } },
      { ...good, trusted: { [ALICE]: ["example.com", "example.com"] } },
      { ...good, trusted: { "": ["example.com"] } },
    ]) {
      expect(parseLinkPolicy(bad), JSON.stringify(bad)).toBeNull();
    }
  });

  it("falls back to the defaults for storage that is broken, oversized or throws", () => {
    for (const stored of ["{", "[]", "null", JSON.stringify({ version: 9 })]) {
      const read = readLinkPolicy(memoryStorage({ [LINK_POLICY_STORAGE_KEY]: stored }));
      expect(read, stored).toBe(DEFAULT_LINK_POLICY);
    }
    const pad = "x".repeat(200_000);
    const big = JSON.stringify({ version: 2, trusted: {}, pad });
    const read = readLinkPolicy(memoryStorage({ [LINK_POLICY_STORAGE_KEY]: big }));
    expect(read).toBe(DEFAULT_LINK_POLICY);
    const throwing = { getItem: () => { throw new Error("blocked"); } } as unknown as Storage;
    expect(readLinkPolicy(throwing)).toBe(DEFAULT_LINK_POLICY);
  });
});

describe("trusting a site", () => {
  it("trusts by exact host, per account, in the order trusted", () => {
    const store = createLinkPolicyStore(() => null);
    store.getState().trustHost(ALICE, "example.com");
    store.getState().trustHost(ALICE, "docs.example.com");
    store.getState().trustHost(BOB, "other.example");
    const { policy } = store.getState();
    expect(policy.trusted[ALICE]).toEqual(["example.com", "docs.example.com"]);
    expect(isTrustedHost(policy, ALICE, "example.com")).toBe(true);
    // Neither a subdomain nor a parent nor another account's trust counts.
    expect(isTrustedHost(policy, ALICE, "evil.example.com")).toBe(false);
    expect(isTrustedHost(policy, ALICE, "com")).toBe(false);
    expect(isTrustedHost(policy, ALICE, "example.com.evil.example")).toBe(false);
    expect(isTrustedHost(policy, BOB, "example.com")).toBe(false);
  });

  it("trusts a look-alike name as a different host, by its ASCII form", () => {
    const store = createLinkPolicyStore(() => null);
    store.getState().trustHost(ALICE, "apple.com");
    expect(isTrustedHost(store.getState().policy, ALICE, "xn--pple-43d.com")).toBe(false);
  });

  it("keeps a host once, refuses what is not a host, and stops at its bounds", () => {
    const store = createLinkPolicyStore(() => null);
    store.getState().trustHost(ALICE, "example.com");
    store.getState().trustHost(ALICE, "example.com");
    store.getState().trustHost(ALICE, "Not A Host");
    store.getState().trustHost("", "example.com");
    expect(store.getState().policy.trusted).toEqual({ [ALICE]: ["example.com"] });
    for (let index = 0; index < MAX_TRUSTED_HOSTS + 5; index += 1) {
      store.getState().trustHost(ALICE, `site${index}.example`);
    }
    expect(store.getState().policy.trusted[ALICE]).toHaveLength(MAX_TRUSTED_HOSTS);
    for (let index = 0; index < MAX_TRUSTING_ACCOUNTS + 3; index += 1) {
      store.getState().trustHost(`account-${index}`, "example.com");
    }
    expect(Object.keys(store.getState().policy.trusted)).toHaveLength(MAX_TRUSTING_ACCOUNTS);
  });

  it("takes trust back at once, dropping an account with none left", () => {
    const store = createLinkPolicyStore(() => null);
    store.getState().trustHost(ALICE, "example.com");
    store.getState().trustHost(ALICE, "docs.example.com");
    store.getState().untrustHost(ALICE, "example.com");
    expect(store.getState().policy.trusted[ALICE]).toEqual(["docs.example.com"]);
    store.getState().untrustHost(ALICE, "docs.example.com");
    expect(store.getState().policy.trusted).toEqual({});
    store.getState().untrustHost(ALICE, "never.example");
    store.getState().untrustHost(BOB, "example.com");
    expect(store.getState().policy.trusted).toEqual({});
  });
});

describe("saving", () => {
  it("keeps the change in memory and says so when storage refuses it", () => {
    const storage = memoryStorage();
    const store = createLinkPolicyStore(() => storage);
    storage.refuse = true;
    store.getState().trustHost(ALICE, "example.com");
    expect(store.getState().policy.trusted[ALICE]).toEqual(["example.com"]);
    expect(store.getState().saveFailed).toBe(true);
    storage.refuse = false;
    store.getState().trustHost(ALICE, "docs.example.com");
    expect(store.getState().saveFailed).toBe(false);
  });

  it("does not call a missing storage a failure", () => {
    const withoutStorage = createLinkPolicyStore(() => null);
    withoutStorage.getState().trustHost(ALICE, "example.com");
    expect(withoutStorage.getState().saveFailed).toBe(false);
  });
});
