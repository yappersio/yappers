// The mini app trust gate's memory on this device (2026-11-23): the one-time safety introduction was
// read, and which app bundles (by their content hash) the account trusts. Stored in the account's
// own part of local storage, like the catalog sources and the other one-time tips; never sent.

import { accountStorage } from "../../shared/storage/scopedStorage";

const KEY = "hub.webxdc.trust.v1";

export interface WebxdcTrustedApp {
  /** The name the card showed when the app was trusted, to spot a changed version by name. */
  name: string;
  videoNotice?: true;
}

export interface WebxdcTrustDocument {
  version: 1;
  /** The one-time introduction was read and confirmed on this device, for this account. */
  intro: boolean;
  /** Trusted bundle hashes, each with the name it was trusted under. */
  apps: Record<string, WebxdcTrustedApp>;
  /** The effective Yapp storage quota the person agreed to, by bundle hash. */
  quotas: Record<string, number>;
}

export type WebxdcTrustStorage = Pick<Storage, "getItem" | "setItem">;

const EMPTY: WebxdcTrustDocument = { version: 1, intro: false, apps: {}, quotas: {} };

function isTrustedApp(value: unknown): value is WebxdcTrustedApp {
  if (typeof value !== "object" || value === null) return false;
  const app = value as Record<string, unknown>;
  return typeof app.name === "string" && (Object.keys(app).length === 1 ||
    (Object.keys(app).length === 2 && app.videoNotice === true));
}

/** The stored trust document, or none when the text is not this version's shape. */
export function parseWebxdcTrust(text: string | null): WebxdcTrustDocument {
  if (text === null) return { ...EMPTY, apps: {}, quotas: {} };
  try {
    const parsed = JSON.parse(text) as Partial<WebxdcTrustDocument>;
    if (parsed.version !== 1 || typeof parsed.intro !== "boolean" || typeof parsed.apps !== "object" || parsed.apps === null) {
      return { ...EMPTY, apps: {}, quotas: {} };
    }
    const apps = parsed.apps as Record<string, unknown>;
    const quotas = parsed.quotas as Record<string, unknown> | undefined;
    const validQuotas = quotas === undefined || (typeof quotas === "object" && quotas !== null &&
      Object.values(quotas).every((value) => typeof value === "number" && Number.isSafeInteger(value) && value >= 0));
    return Object.values(apps).every(isTrustedApp) && validQuotas
      ? { version: 1, intro: parsed.intro, apps: apps as Record<string, WebxdcTrustedApp>,
          quotas: (quotas ?? {}) as Record<string, number> }
      : { ...EMPTY, apps: {}, quotas: {} };
  } catch {
    return { ...EMPTY, apps: {}, quotas: {} };
  }
}

/** Names are compared as the card showed them: trimmed, without case. */
function sameName(left: string, right: string): boolean {
  return left.trim().toLocaleLowerCase() === right.trim().toLocaleLowerCase();
}

/**
 * The trust gate's storage, bound to one account's local storage by default. A test passes its own
 * storage; a store that refuses an answer reads as nothing trusted and drops a write, as the
 * catalog sources do.
 */
export function createWebxdcTrust(storage: () => WebxdcTrustStorage | null = () => accountStorage) {
  function read(): WebxdcTrustDocument {
    try {
      return parseWebxdcTrust(storage()?.getItem(KEY) ?? null);
    } catch {
      return { ...EMPTY, apps: {}, quotas: {} };
    }
  }

  function write(document: WebxdcTrustDocument): void {
    try {
      storage()?.setItem(KEY, JSON.stringify(document));
    } catch {
      // Storage refused: the gate asks again; nothing else depends on the note.
    }
  }

  return {
    read,
    introAccepted(): boolean {
      return read().intro;
    },
    acceptIntro(): void {
      const document = read();
      if (!document.intro) write({ ...document, intro: true });
    },
    isTrusted(hash: string): boolean {
      return Object.hasOwn(read().apps, hash);
    },
    hasVideoNotice(hash: string): boolean {
      return read().apps[hash]?.videoNotice === true;
    },
    /** Remember this bundle's hash as trusted, under the name the card showed. */
    trust(hash: string, name: string): void {
      const document = read();
      write({ ...document, apps: { ...document.apps, [hash]: { name, videoNotice: true } } });
    },
    /** Whether a trusted app of the same name was trusted under a different hash before. */
    changed(hash: string, name: string): boolean {
      const document = read();
      if (Object.hasOwn(document.apps, hash)) return false;
      return Object.values(document.apps).some((app) => sameName(app.name, name));
    },
    /** The effective quota the person agreed to for this bundle, 0 when never asked. */
    quota(hash: string): number {
      return read().quotas[hash] ?? 0;
    },
    grantQuota(hash: string, bytes: number): void {
      const document = read();
      write({ ...document, quotas: { ...document.quotas, [hash]: bytes } });
    },
  };
}

export const webxdcTrust = createWebxdcTrust();
