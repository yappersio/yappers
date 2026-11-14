import type { CommandRecent } from "./types";

const RECENTS_VERSION = 1;
const MAX_RECENTS = 20;
const MAX_AGE_MS = 30 * 24 * 60 * 60 * 1_000;
const STORAGE_PREFIX = "hub.command-recents.v1.";
const SAFE_DESTINATION =
  /^(?:place|person|message|device|activity|settings|space|channel):[A-Za-z0-9._:@-]{1,180}$/u;

interface PersistedRecents {
  version: 1;
  accountId: string;
  items: CommandRecent[];
}

export function readCommandRecents(
  storage: Storage,
  accountId: string,
  nowMs = Date.now(),
): CommandRecent[] {
  const key = commandRecentsKey(accountId);
  try {
    const raw = storage.getItem(key);
    if (raw === null || new TextEncoder().encode(raw).byteLength > 8_192) {
      if (raw !== null) storage.removeItem(key);
      return [];
    }
    const parsed: unknown = JSON.parse(raw);
    if (!isRecord(parsed) || parsed.version !== RECENTS_VERSION) return [];
    if (parsed.accountId !== accountId || !Array.isArray(parsed.items)) return [];
    return parsed.items
      .filter((item): item is CommandRecent => isRecent(item, nowMs))
      .sort(
        (left, right) =>
          right.usedAtMs - left.usedAtMs ||
          left.destinationId.localeCompare(right.destinationId),
      )
      .slice(0, MAX_RECENTS);
  } catch {
    return [];
  }
}

export function recordCommandRecent(
  storage: Storage,
  accountId: string,
  destinationId: string,
  usedAtMs = Date.now(),
): CommandRecent[] {
  if (!SAFE_DESTINATION.test(destinationId) || !Number.isSafeInteger(usedAtMs)) {
    return readCommandRecents(storage, accountId, usedAtMs);
  }
  const items = [
    { destinationId, usedAtMs },
    ...readCommandRecents(storage, accountId, usedAtMs).filter(
      (item) => item.destinationId !== destinationId,
    ),
  ].slice(0, MAX_RECENTS);
  const value: PersistedRecents = {
    version: RECENTS_VERSION,
    accountId,
    items,
  };
  try {
    storage.setItem(commandRecentsKey(accountId), JSON.stringify(value));
  } catch {
    return readCommandRecents(storage, accountId, usedAtMs);
  }
  return items;
}

export function clearCommandRecents(storage: Storage, accountId: string): void {
  storage.removeItem(commandRecentsKey(accountId));
}

/** #173: forgets every recent whose destination `forget` names, and returns what remains. */
export function forgetCommandRecents(
  storage: Storage,
  accountId: string,
  forget: (destinationId: string) => boolean,
): CommandRecent[] {
  const items = readCommandRecents(storage, accountId);
  const kept = items.filter((item) => !forget(item.destinationId));
  if (kept.length === items.length) return items;
  const value: PersistedRecents = { version: RECENTS_VERSION, accountId, items: kept };
  try {
    storage.setItem(commandRecentsKey(accountId), JSON.stringify(value));
  } catch {
    return items;
  }
  return kept;
}

export function commandRecentsKey(accountId: string): string {
  return `${STORAGE_PREFIX}${encodeURIComponent(accountId)}`;
}

function isRecent(value: unknown, nowMs: number): value is CommandRecent {
  if (!isRecord(value)) return false;
  return (
    typeof value.destinationId === "string" &&
    SAFE_DESTINATION.test(value.destinationId) &&
    typeof value.usedAtMs === "number" &&
    Number.isSafeInteger(value.usedAtMs) &&
    value.usedAtMs <= nowMs &&
    value.usedAtMs >= nowMs - MAX_AGE_MS
  );
}

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}
