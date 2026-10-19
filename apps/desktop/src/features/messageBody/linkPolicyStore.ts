// What this device lets a message's links do (test round 1, wave 4, T6 and T16): the sites the
// reader trusts, so a link to one opens without the question, and whether link previews (Space
// invitation cards, image and video embeds) load at all. Device-local, like the notification
// preferences: one strict JSON document in `hub.linkPolicy.v1`, read when this module loads and
// written on every change. Trust is kept per account, since one device can hold more than one:
// a site trusted by one account is still asked about by another.
//
// A site is trusted by its host as the platform parses it (ASCII, `xn--` labels for a non-ASCII
// name), without port or credentials, so "example.com" never trusts "evil.example.com" nor
// "example.com.evil.example", and a look-alike name is a different host. Previews load a page's
// or a peer's answer the moment a message scrolls into view, which tells that site the IP address:
// Standard defaults on and Private defaults off. A saved explicit choice wins in either mode.
// The singleton starts with previews held off until the device setting has been read.

import { useStore } from "zustand";
import { createStore, type StoreApi } from "zustand/vanilla";

const LINK_POLICY_VERSION = 1;
export const LINK_POLICY_STORAGE_KEY = "hub.linkPolicy.v1";
const LINK_POLICY_MAX_BYTES = 131_072;
/** At most this many trusted sites per account; one past the cap is not kept. */
export const MAX_TRUSTED_HOSTS = 256;
/** At most this many accounts keep trusted sites on one device. */
export const MAX_TRUSTING_ACCOUNTS = 16;
const MAX_HOST_LENGTH = 253;

export interface LinkPolicy {
  version: 1;
  /** Automatic image, player metadata and Space invitation fetches are allowed. */
  previews: boolean;
  /** null follows this device; absent in legacy v1 documents means an explicit previews value. */
  previewChoice?: boolean | null;
  /** The trusted hosts of each account, in the order they were trusted. */
  trusted: Readonly<Record<string, readonly string[]>>;
}

export const DEFAULT_LINK_POLICY: LinkPolicy = {
  version: LINK_POLICY_VERSION,
  previews: true,
  previewChoice: null,
  trusted: {},
};

const DOCUMENT_KEYS = ["version", "previews", "trusted"] as const;

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

function validHost(host: unknown): host is string {
  return (
    typeof host === "string" &&
    host.length > 0 &&
    host.length <= MAX_HOST_LENGTH &&
    host === host.toLowerCase() &&
    !/[\s/?#@\\]/u.test(host)
  );
}

/**
 * Strict parse: an unknown key, a wrong type, a host that is not one, a repeat or a list past its
 * bound makes the whole document invalid (`null`); the caller uses the defaults.
 */
export function parseLinkPolicy(input: unknown): LinkPolicy | null {
  if (!isRecord(input)) return null;
  const keys = Object.keys(input);
  if (!DOCUMENT_KEYS.every((key) => keys.includes(key)) ||
      keys.some((key) => ![...DOCUMENT_KEYS, "previewChoice"].includes(key))) {
    return null;
  }
  if (input.version !== LINK_POLICY_VERSION || typeof input.previews !== "boolean") return null;
  if ("previewChoice" in input && input.previewChoice !== null && typeof input.previewChoice !== "boolean") return null;
  if (!isRecord(input.trusted)) return null;
  const accounts = Object.entries(input.trusted);
  if (accounts.length > MAX_TRUSTING_ACCOUNTS) return null;
  const trusted: Record<string, readonly string[]> = {};
  for (const [accountId, hosts] of accounts) {
    if (accountId.length === 0 || !Array.isArray(hosts) || hosts.length > MAX_TRUSTED_HOSTS) {
      return null;
    }
    if (!hosts.every(validHost) || new Set(hosts).size !== hosts.length) return null;
    trusted[accountId] = hosts;
  }
  return { version: LINK_POLICY_VERSION, previews: input.previews, trusted,
    ...("previewChoice" in input ? { previewChoice: input.previewChoice as boolean | null } : {}) };
}

function byteLength(value: string): number {
  return new TextEncoder().encode(value).byteLength;
}

/** The stored policy, or the defaults; synchronous and never throws. */
export function readLinkPolicy(storage: Storage | null): LinkPolicy {
  if (storage === null) return DEFAULT_LINK_POLICY;
  try {
    const serialized = storage.getItem(LINK_POLICY_STORAGE_KEY);
    if (serialized === null || byteLength(serialized) > LINK_POLICY_MAX_BYTES) {
      return DEFAULT_LINK_POLICY;
    }
    return parseLinkPolicy(JSON.parse(serialized)) ?? DEFAULT_LINK_POLICY;
  } catch {
    return DEFAULT_LINK_POLICY;
  }
}

/** Writes the policy; false when storage refused it (the caller keeps it in memory). */
function writeLinkPolicy(policy: LinkPolicy, storage: Storage | null): boolean {
  if (storage === null) return false;
  const serialized = JSON.stringify(policy);
  if (byteLength(serialized) > LINK_POLICY_MAX_BYTES) return false;
  try {
    storage.setItem(LINK_POLICY_STORAGE_KEY, serialized);
    return true;
  } catch {
    return false;
  }
}

/** Whether `host` (ASCII, as `linkFacts` gives it) is one `accountId` trusts. */
export function isTrustedHost(policy: LinkPolicy, accountId: string, host: string): boolean {
  return policy.trusted[accountId]?.includes(host) === true;
}

export interface LinkPolicyState {
  policy: LinkPolicy;
  /**
   * True after a write failed; the in-memory policy stays in use. Never set without storage:
   * there nothing is expected to persist, so nothing failed.
   */
  saveFailed: boolean;
  setPreviews(previews: boolean): void;
  setPreviewDefault(enabled: boolean): void;
  /** Trusts `host` for `accountId`; a host already trusted or past a bound changes nothing. */
  trustHost(accountId: string, host: string): void;
  untrustHost(accountId: string, host: string): void;
}

export type LinkPolicyStore = StoreApi<LinkPolicyState>;

export function createLinkPolicyStore(getStorage: () => Storage | null, previewDefault = true): LinkPolicyStore {
  return createStore<LinkPolicyState>()((set, get) => {
    const commit = (policy: LinkPolicy) => {
      const storage = getStorage();
      const saved = writeLinkPolicy(policy, storage);
      set({ policy, saveFailed: storage !== null && !saved });
    };
    return {
      policy: withPreviewDefault(readLinkPolicy(getStorage()), previewDefault),
      saveFailed: false,
      setPreviews(previews) {
        const { policy } = get();
        if (policy.previews !== previews || policy.previewChoice === null) {
          commit({ ...policy, previews, previewChoice: previews });
        }
      },
      setPreviewDefault(enabled) {
        set({ policy: withPreviewDefault(get().policy, enabled) });
      },
      trustHost(accountId, host) {
        const { policy } = get();
        if (!validHost(host) || accountId.length === 0) return;
        const held = policy.trusted[accountId] ?? [];
        if (held.includes(host) || held.length >= MAX_TRUSTED_HOSTS) return;
        const accounts = Object.keys(policy.trusted).length;
        if (held.length === 0 && accounts >= MAX_TRUSTING_ACCOUNTS) return;
        commit({ ...policy, trusted: { ...policy.trusted, [accountId]: [...held, host] } });
      },
      untrustHost(accountId, host) {
        const { policy } = get();
        const held = policy.trusted[accountId];
        if (held === undefined || !held.includes(host)) return;
        const rest = held.filter((entry) => entry !== host);
        const { [accountId]: _dropped, ...others } = policy.trusted;
        const trusted = rest.length === 0 ? others : { ...others, [accountId]: rest };
        commit({ ...policy, trusted });
      },
    };
  });
}

/** Legacy documents already contain the reader's choice; new unset documents keep following the device. */
export function withPreviewDefault(policy: LinkPolicy, enabled: boolean): LinkPolicy {
  const previews = policy.previewChoice === null ? enabled : policy.previewChoice ?? policy.previews;
  return previews === policy.previews ? policy : { ...policy, previews };
}

export const linkPolicyStore = createLinkPolicyStore(() => {
  try {
    return typeof window === "undefined" ? null : window.localStorage;
  } catch {
    return null;
  }
}, false);

function useLinkPolicy<Selected>(selector: (state: LinkPolicyState) => Selected): Selected {
  return useStore(linkPolicyStore, selector);
}

/** Whether automatic previews load after applying the device default and explicit choice. */
export function usePreviewsEnabled(): boolean {
  return useLinkPolicy((state) => state.policy.previews);
}

const NO_HOSTS: readonly string[] = [];

/** The hosts `accountId` trusts, in the order they were trusted. */
export function useTrustedHosts(accountId: string): readonly string[] {
  return useLinkPolicy((state) => state.policy.trusted[accountId] ?? NO_HOSTS);
}
