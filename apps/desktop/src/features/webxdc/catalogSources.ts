// Which instances this device added from the signed catalog, and the entry it verified: App info
// shows it as the source. A note of this device only (the instance message carries no catalog
// field); any other version or shape is invalid and reads as "a file".

import { accountStorage } from "../../shared/storage/scopedStorage";

const KEY = "hub.webxdc.catalog-sources.v1";

export interface CatalogSource {
  appId: string;
  version: string;
  sha256: string;
  keyFingerprint: string;
}

interface Stored {
  version: 1;
  sources: Record<string, CatalogSource>;
}

function isSource(value: unknown): value is CatalogSource {
  if (typeof value !== "object" || value === null) return false;
  const source = value as Record<string, unknown>;
  return ["appId", "version", "sha256", "keyFingerprint"].every((key) => typeof source[key] === "string")
    && Object.keys(source).length === 4;
}

/** The stored sources, or none when the stored document is not this version's shape. */
export function parseCatalogSources(text: string | null): Record<string, CatalogSource> {
  if (text === null) return {};
  try {
    const parsed = JSON.parse(text) as Partial<Stored>;
    if (parsed.version !== 1 || typeof parsed.sources !== "object" || parsed.sources === null) return {};
    const sources = parsed.sources as Record<string, unknown>;
    return Object.values(sources).every(isSource) ? (sources as Record<string, CatalogSource>) : {};
  } catch {
    return {};
  }
}

function read(): Record<string, CatalogSource> {
  try {
    return parseCatalogSources(accountStorage.getItem(KEY));
  } catch {
    return {};
  }
}

function write(sources: Record<string, CatalogSource>): void {
  try {
    accountStorage.setItem(KEY, JSON.stringify({ version: 1, sources } satisfies Stored));
  } catch {
    // Storage refused: App info shows the app as a file, nothing else depends on it.
  }
}

export function catalogSourceOf(instance: string): CatalogSource | null {
  return read()[instance] ?? null;
}

export function rememberCatalogSource(instance: string, source: CatalogSource): void {
  write({ ...read(), [instance]: source });
}

export function forgetCatalogSource(instance: string): void {
  const sources = read();
  if (!(instance in sources)) return;
  delete sources[instance];
  write(sources);
}
