// Synchronous storage of the appearance document (design-system 2.3). Reads
// never throw: a missing, oversized or invalid document becomes the defaults
// and is written back.

import {
  APPEARANCE_MAX_BYTES,
  APPEARANCE_STORAGE_KEY,
  DEFAULT_APPEARANCE,
  parseAppearance,
  type AppearanceDocument,
} from "./appearanceSchema";

export interface AppearanceRead {
  document: AppearanceDocument;
  /** True when the device had no stored document (a first run). */
  fresh: boolean;
}

function browserStorage(): Storage | null {
  try {
    return typeof window === "undefined" ? null : window.localStorage;
  } catch {
    return null;
  }
}

function byteLength(value: string): number {
  return new TextEncoder().encode(value).byteLength;
}

export function readAppearanceWithState(storage: Storage | null = browserStorage()): AppearanceRead {
  if (storage === null) return { document: DEFAULT_APPEARANCE, fresh: true };
  let serialized: string | null;
  try {
    serialized = storage.getItem(APPEARANCE_STORAGE_KEY);
  } catch {
    return { document: DEFAULT_APPEARANCE, fresh: true };
  }
  if (serialized === null) {
    writeAppearance(DEFAULT_APPEARANCE, storage);
    return { document: DEFAULT_APPEARANCE, fresh: true };
  }
  let parsed: AppearanceDocument | null = null;
  if (byteLength(serialized) <= APPEARANCE_MAX_BYTES) {
    try {
      parsed = parseAppearance(JSON.parse(serialized));
    } catch {
      parsed = null;
    }
  }
  if (parsed === null) {
    writeAppearance(DEFAULT_APPEARANCE, storage);
    return { document: DEFAULT_APPEARANCE, fresh: false };
  }
  return { document: parsed, fresh: false };
}

/** The stored document, or the defaults; synchronous and never throws. */
export function readAppearance(storage?: Storage): AppearanceDocument {
  return readAppearanceWithState(storage ?? browserStorage()).document;
}

/** Writes the document; false when storage refused it (the caller keeps it in memory). */
export function writeAppearance(
  document: AppearanceDocument,
  storage: Storage | null = browserStorage(),
): boolean {
  if (storage === null) return false;
  const serialized = JSON.stringify(document);
  if (byteLength(serialized) > APPEARANCE_MAX_BYTES) return false;
  try {
    storage.setItem(APPEARANCE_STORAGE_KEY, serialized);
    return true;
  } catch {
    return false;
  }
}
