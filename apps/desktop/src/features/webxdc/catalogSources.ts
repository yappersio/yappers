// Which instances this device added from the signed catalog, and the entry it verified: App info
// shows it as the source. A note of this device only (the instance message carries no catalog
// field); any other version or shape is invalid and reads as "a file". An app room keeps its
// instance when its app is updated, so a note speaks only for the bundle it was verified for:
// without that bundle's hash, or with another's, the app reads as a file too.

import { accountStorage } from "../../shared/storage/scopedStorage";

const KEY = "hub.webxdc.catalog-sources.v1";

export interface CatalogSource {
  appId: string;
  version: string;
  sha256: string;
  keyFingerprint: string;
}

/** A catalog entry with the bundle it was verified for (the app bundle's BLAKE3, as `bundleHash`). */
export interface VerifiedCatalogSource extends CatalogSource {
  bundleHash: string;
}

interface Stored {
  version: 1;
  sources: Record<string, CatalogSource>;
  /** The hash of the bundle each source was verified for, by instance; absent in older documents. */
  bundles?: Record<string, string>;
}

interface Notes {
  sources: Record<string, CatalogSource>;
  bundles: Record<string, string>;
}

function isSource(value: unknown): value is CatalogSource {
  if (typeof value !== "object" || value === null) return false;
  const source = value as Record<string, unknown>;
  return ["appId", "version", "sha256", "keyFingerprint"].every((key) => typeof source[key] === "string")
    && Object.keys(source).length === 4;
}

/** The stored notes, or none when the stored document is not this version's shape. */
export function parseCatalogSources(text: string | null): Notes {
  const none = { sources: {}, bundles: {} };
  if (text === null) return none;
  try {
    const parsed = JSON.parse(text) as Partial<Stored>;
    if (parsed.version !== 1 || typeof parsed.sources !== "object" || parsed.sources === null) return none;
    if (!Object.values(parsed.sources).every(isSource)) return none;
    const bundles = typeof parsed.bundles === "object" && parsed.bundles !== null
      && Object.values(parsed.bundles).every((hash) => typeof hash === "string") ? parsed.bundles : {};
    return { sources: parsed.sources, bundles };
  } catch {
    return none;
  }
}

function read(): Notes {
  try {
    return parseCatalogSources(accountStorage.getItem(KEY));
  } catch {
    return { sources: {}, bundles: {} };
  }
}

function write(notes: Notes): void {
  try {
    accountStorage.setItem(KEY, JSON.stringify({ version: 1, ...notes } satisfies Stored));
  } catch {
    // Storage refused: App info shows the app as a file, nothing else depends on it.
  }
}

/** The catalog entry verified for exactly the bundle `instance` runs, or null. */
export function catalogSourceOf({ instance, bundleHash }: { instance: string; bundleHash: string }): CatalogSource | null {
  const { sources, bundles } = read();
  return bundles[instance] === bundleHash ? sources[instance] ?? null : null;
}

export function rememberCatalogSource(instance: string, { bundleHash, ...source }: VerifiedCatalogSource): void {
  const { sources, bundles } = read();
  write({ sources: { ...sources, [instance]: source }, bundles: { ...bundles, [instance]: bundleHash } });
}

export function forgetCatalogSource(instance: string): void {
  const notes = read();
  if (!(instance in notes.sources)) return;
  delete notes.sources[instance];
  delete notes.bundles[instance];
  write(notes);
}
