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
import {
  accountStorage,
  deviceStorage,
  LOOK_SEED_KEY,
} from "../../shared/storage/scopedStorage";

export interface AppearanceRead {
  document: AppearanceDocument;
  /** True when the account had no stored document (a first run). */
  fresh: boolean;
}

function byteLength(value: string): number {
  return new TextEncoder().encode(value).byteLength;
}

/**
 * The look handed to a newly added account: its document, or `null` when
 * there is none, it is oversized or it is not a valid document. The seed is
 * deleted whether or not it can be used.
 */
function takeLookSeed(): AppearanceDocument | null {
  let seeded: string | null;
  try {
    seeded = deviceStorage.getItem(LOOK_SEED_KEY);
  } catch {
    return null;
  }
  if (seeded === null) return null;
  try {
    deviceStorage.removeItem(LOOK_SEED_KEY);
  } catch {
    // An unwritable store keeps it; the account still opens on the defaults.
  }
  if (byteLength(seeded) > APPEARANCE_MAX_BYTES) return null;
  try {
    return parseAppearance(JSON.parse(seeded));
  } catch {
    return null;
  }
}

/** Writes the open account's look for the account about to be added. */
export function writeLookSeed(document: AppearanceDocument): void {
  try {
    deviceStorage.setItem(LOOK_SEED_KEY, JSON.stringify(document));
  } catch {
    // The added account opens on the defaults.
  }
}

export function readAppearanceWithState(storage: Storage | null = accountStorage): AppearanceRead {
  // A look handed to an account that is being added lives for one boot only.
  const seeded = takeLookSeed();
  if (storage === null) return { document: DEFAULT_APPEARANCE, fresh: true };
  let serialized: string | null;
  try {
    serialized = storage.getItem(APPEARANCE_STORAGE_KEY);
  } catch {
    return { document: DEFAULT_APPEARANCE, fresh: true };
  }
  if (serialized === null) {
    if (seeded !== null) {
      writeAppearance(seeded, storage);
      return { document: seeded, fresh: false };
    }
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

/** Writes the document; false when storage refused it (the caller keeps it in memory). */
export function writeAppearance(
  document: AppearanceDocument,
  storage: Storage | null = accountStorage,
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
