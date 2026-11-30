// Browser storage partitioned by account. One WebView profile serves every
// account on this device, so the page scopes its own storage: every account
// key lives under `a.<slot>.`, every account IndexedDB database is named
// `<name>@<slot>`, and only a short allowlist of device keys stays shared.
// The open account's slot is the mirror the host writes before it reloads
// the page; it is read once, at import, and never changes for a page load.
// This is the only module that touches `localStorage`, `sessionStorage` or
// `indexedDB` directly (storageScope.test.ts enforces it).

/** The device key holding the open account's slot; the host writes it, then reloads the page. */
export const ACTIVE_SLOT_KEY = "yappers.active-slot.v1";

/** The device key holding a look handed to an account that is being added. */
export const LOOK_SEED_KEY = "yappers.look-seed.v1";

/** The device's UI language. */
export const LOCALE_KEY = "hub.locale.v1";

/** The device's mobile haptic choice. */
export const MOBILE_HAPTICS_KEY = "hub.mobile.haptics.v1";

/** The device's "Match app icon to look" choice (mobile, default off). */
export const APP_ICON_MATCH_KEY = "hub.app-icon-match.v1";

/** The device's push-to-talk key: it names this machine's keyboard. */
export const VOICE_SHORTCUT_KEY = "hub.voice.pushToTalkShortcut.v1";

/** The switch in progress, kept in session storage across the host's reload. */
export const ACCOUNT_SWITCHING_KEY = "yappers.account-switching.v1";

/** The one-shot guard against reloading forever on a slot mirror that will not stick. */
export const MIRROR_RELOAD_KEY = "yappers.account-mirror-reload.v1";

/** The keys that belong to the device rather than to an account. */
export const DEVICE_KEYS = [
  LOCALE_KEY, MOBILE_HAPTICS_KEY, APP_ICON_MATCH_KEY, VOICE_SHORTCUT_KEY, ACTIVE_SLOT_KEY,
  LOOK_SEED_KEY,
] as const;

/** One of the device keys. */
export type DeviceKey = (typeof DEVICE_KEYS)[number];

/** The device's session keys: one page load's own state, kept across a reload. */
export const DEVICE_SESSION_KEYS = [ACCOUNT_SWITCHING_KEY, MIRROR_RELOAD_KEY] as const;

/** One of the device session keys. */
export type DeviceSessionKey = (typeof DEVICE_SESSION_KEYS)[number];

/** The device inbox database (app/notifications/deviceInboxDatabase.ts). */
export const DEVICE_INBOX_DATABASE = "yappers-device-inbox";

/** The managed chat backgrounds database (features/messages/appearance). */
export const MANAGED_BACKGROUNDS_DATABASE = "hub-managed-backgrounds-v1";

/** The sized artwork cache database (shared/ui/portal/artCacheDb.ts). */
export const ART_CACHE_DATABASE = "hub-art-cache";

/** Every account database; the sweep deletes these by name where the browser cannot list databases. */
const ACCOUNT_DATABASES = [DEVICE_INBOX_DATABASE, MANAGED_BACKGROUNDS_DATABASE, ART_CACHE_DATABASE] as const;

const SLOT_PATTERN = /^[0-9a-f]{16}$/;
/** A slot's keys: `a.<slot>.` at epoch 0, `a.<slot>~<epoch>.` past it (never-brick D03). */
const SLOT_KEY_PATTERN = /^a\.([0-9a-f]{16})(?:~[1-9][0-9]*)?\./;
/** A slot's databases: `<name>@<slot>` at epoch 0, `<name>@<slot>~<epoch>` past it. */
const SLOT_DATABASE_PATTERN = /@([0-9a-f]{16})(?:~[1-9][0-9]*)?$/;

/** Whether `value` is a slot: exactly 16 lowercase hex characters. */
export function isSlot(value: unknown): value is string {
  return typeof value === "string" && SLOT_PATTERN.test(value);
}

/** The page's `localStorage`, or `null` where it cannot be reached (a private window can throw). */
function rawLocal(): Storage | null {
  try {
    return globalThis.localStorage ?? null;
  } catch {
    return null;
  }
}

/** The page's `sessionStorage`, or `null` where it cannot be reached. */
function rawSession(): Storage | null {
  try {
    return globalThis.sessionStorage ?? null;
  } catch {
    return null;
  }
}

/** The page's `indexedDB`, or `null` where it cannot be reached. */
function rawIndexedDb(): IDBFactory | null {
  try {
    return globalThis.indexedDB ?? null;
  } catch {
    return null;
  }
}

/**
 * The slot mirror's value for `slot` at page-storage `epoch` (never-brick D03): the slot alone
 * at epoch 0, else `<slot>:<epoch>`.
 */
export function slotMirrorValue(slot: string, epoch: number): string {
  return epoch === 0 ? slot : `${slot}:${epoch}`;
}

/** Reads the slot mirror and its storage epoch; a value that is neither counts as absent. */
function readMirror(): { slot: string; epoch: number } | null {
  try {
    const value = rawLocal()?.getItem(ACTIVE_SLOT_KEY) ?? null;
    if (value === null) return null;
    const [slot, epochText] = value.split(":", 2);
    if (!isSlot(slot)) return null;
    if (epochText === undefined) return { slot, epoch: 0 };
    const epoch = Number(epochText);
    return /^[1-9][0-9]{0,9}$/.test(epochText) && epoch <= 0xffff_ffff ? { slot, epoch } : null;
  } catch {
    return null;
  }
}

/** Reads the slot mirror; a value that is not a slot counts as absent. */
function readSlotMirror(): string | null {
  return readMirror()?.slot ?? null;
}

/**
 * The preview world's one account (`npm run dev:preview`): its slot is the
 * mirror there, set before any store reads it. Equal to `PREVIEW_SLOT` in
 * `e2e/preview/ids.mjs`; release builds drop the branch that uses it.
 */
export const PREVIEW_SLOT = "7072657669657701";

/** Reads the slot mirror at import; an unbound preview world opens its fixed account. */
function readActiveSlot(): string | null {
  const mirrored = readSlotMirror();
  if (mirrored !== null || import.meta.env.VITE_HUB_PREVIEW !== "1") return mirrored;
  correctSlotMirror(PREVIEW_SLOT);
  return readSlotMirror();
}

/** The open account's slot for this page load, or `null` before the first bind. */
const activeSlot: string | null = readActiveSlot();

/** The open slot's page-storage epoch for this page load (0 unless a purge was given up). */
const activeEpoch: number = activeSlot === null ? 0 : (readMirror()?.epoch ?? 0);

/**
 * The namespace the open account's keys and databases use: the slot, and past epoch 0 the
 * slot and `~<epoch>`, so a slot that moved to a fresh namespace never reads the old account's
 * data. `~` appears in no slot, key prefix or database name, so the namespaces never overlap;
 * both forms still name the slot to the sweep and the purge.
 */
const namespace = (slot: string): string => (activeEpoch === 0 ? slot : `${slot}~${activeEpoch}`);
const keyPrefix = (slot: string): string => `a.${namespace(slot)}.`;

/** The open account's slot for this page load, or `null` before the first bind. */
export function currentSlot(): string | null {
  return activeSlot;
}

/** Every key of `storage`, read safely; `strict` lets an unreadable store refuse the caller. */
function keysOf(storage: Storage, strict = false): string[] {
  const keys: string[] = [];
  try {
    for (let index = 0; index < storage.length; index += 1) {
      const key = storage.key(index);
      if (key !== null) keys.push(key);
    }
  } catch (error) {
    // An unreadable store lists nothing, unless the caller cannot proceed without it.
    if (strict) throw error;
  }
  return keys;
}

/**
 * A `Storage` that keeps one slot's keys under `a.<slot>.` in the underlying
 * store. Without a slot, reads answer `null` and writes are dropped, so
 * nothing account-scoped is ever written under a shared name. With a slot it
 * throws what the browser throws (blocked site data, a full quota), like a
 * real `Storage`: every store keeps its own try/catch and its own answer to
 * a refusal (a `saveFailed` flag, a refused export).
 */
class SlotStorage implements Storage {
  [name: string]: unknown;

  readonly #raw: () => Storage | undefined;
  readonly #prefix: string | null;

  constructor(raw: () => Storage | undefined, slot: string | null) {
    this.#raw = raw;
    this.#prefix = slot === null ? null : keyPrefix(slot);
  }

  /** This slot's keys, without the prefix; none where the store cannot be read. */
  #ownKeys(): string[] {
    const prefix = this.#prefix;
    if (prefix === null) return [];
    let raw: Storage | undefined;
    try {
      raw = this.#raw();
    } catch {
      return [];
    }
    if (raw === undefined) return [];
    return keysOf(raw).filter((key) => key.startsWith(prefix)).map((key) => key.slice(prefix.length));
  }

  get length(): number {
    return this.#ownKeys().length;
  }

  key(index: number): string | null {
    return this.#ownKeys()[index] ?? null;
  }

  getItem(key: string): string | null {
    if (this.#prefix === null) return null;
    return this.#raw()?.getItem(this.#prefix + key) ?? null;
  }

  setItem(key: string, value: string): void {
    if (this.#prefix === null) return;
    this.#raw()?.setItem(this.#prefix + key, value);
  }

  removeItem(key: string): void {
    if (this.#prefix === null) return;
    this.#raw()?.removeItem(this.#prefix + key);
  }

  clear(): void {
    for (const key of this.#ownKeys()) this.removeItem(key);
  }
}

/** The open account's part of `localStorage`. */
export const accountStorage: Storage = new SlotStorage(() => globalThis.localStorage, activeSlot);

/** The open account's part of `sessionStorage`. */
export const accountSessionStorage: Storage = new SlotStorage(() => globalThis.sessionStorage, activeSlot);

/**
 * The device's own keys in `localStorage`: the allowlist in `DEVICE_KEYS`,
 * nothing else. Like `accountStorage`, it throws what the browser throws.
 */
export const deviceStorage = {
  getItem(key: DeviceKey): string | null {
    return globalThis.localStorage?.getItem(key) ?? null;
  },
  setItem(key: DeviceKey, value: string): void {
    globalThis.localStorage?.setItem(key, value);
  },
  removeItem(key: DeviceKey): void {
    globalThis.localStorage?.removeItem(key);
  },
};

/** The device storage's shape, for stores that take their storage as a parameter. */
export type DeviceStorage = typeof deviceStorage;

/** The device's own keys in `sessionStorage`: the allowlist in `DEVICE_SESSION_KEYS`. */
export const deviceSessionStorage = {
  getItem(key: DeviceSessionKey): string | null {
    return globalThis.sessionStorage?.getItem(key) ?? null;
  },
  setItem(key: DeviceSessionKey, value: string): void {
    globalThis.sessionStorage?.setItem(key, value);
  },
  removeItem(key: DeviceSessionKey): void {
    globalThis.sessionStorage?.removeItem(key);
  },
};

/** The open account's IndexedDB database called `name`: `<name>@<slot>`. Throws before the first bind. */
export function accountDatabaseName(name: string): string {
  if (activeSlot === null) throw new Error("account_storage_unbound");
  return `${name}@${namespace(activeSlot)}`;
}

/** Databases this page opened, by name: a purge closes its own handles before it retries a delete. */
const openedDatabases = new Map<string, Set<IDBDatabase>>();

/** Remembers a database handle this page opened, so a later purge can close it. */
function rememberDatabase(name: string, request: IDBOpenDBRequest): void {
  try {
    const databases = openedDatabases.get(name) ?? new Set<IDBDatabase>();
    databases.add(request.result);
    openedDatabases.set(name, databases);
  } catch {
    // A handle that cannot be read is not one this page can close.
  }
}

/** Closes this page's own handles of `name`. */
function closeOpenedDatabases(name: string): void {
  for (const database of openedDatabases.get(name) ?? []) {
    try {
      database.close();
    } catch {
      // An already-closed handle stays closed; the retry waits for the other connections.
    }
  }
  openedDatabases.delete(name);
}

/**
 * Deletes one database, awaiting its request. A `blocked` request means a connection is
 * still open: this page closes its own handles and retries once, and the request settles
 * when the last connection lets go.
 */
function deleteDatabase(factory: IDBFactory, name: string): Promise<void> {
  return new Promise((resolve, reject) => {
    let retried = false;
    const attempt = () => {
      let request: IDBOpenDBRequest;
      try {
        request = factory.deleteDatabase(name);
      } catch (error) {
        reject(error);
        return;
      }
      request.onblocked = () => {
        closeOpenedDatabases(name);
        if (retried) return;
        retried = true;
        attempt();
      };
      request.onsuccess = () => resolve();
      request.onerror = () => reject(request.error ?? new Error("indexeddb_delete_failed"));
    };
    attempt();
  });
}

/**
 * Opens the open account's IndexedDB database called `name` at `version`;
 * `null` where the page has no IndexedDB. Throws before the first bind.
 */
export function openAccountDatabase(name: string, version: number): IDBOpenDBRequest | null {
  const factory = rawIndexedDb();
  if (factory === null) return null;
  const database = accountDatabaseName(name);
  const request = factory.open(database, version);
  if (typeof request.addEventListener === "function") {
    request.addEventListener("success", () => rememberDatabase(database, request));
  }
  return request;
}

/** Removes every key of `slot` from `storage`, in every epoch's namespace; a refusal reaches the caller. */
function removeSlotKeys(storage: Storage | null, slot: string): void {
  if (storage === null) return;
  for (const key of keysOf(storage, true)) {
    if (SLOT_KEY_PATTERN.exec(key)?.[1] === slot) storage.removeItem(key);
  }
}

/** Removes every `a.<slot>.` key of a slot not in `known`; answers the slots it found. */
function sweepKeys(storage: Storage | null, known: ReadonlySet<string>, found: Set<string>): void {
  if (storage === null) return;
  for (const key of keysOf(storage)) {
    const slot = SLOT_KEY_PATTERN.exec(key)?.[1];
    if (slot === undefined || known.has(slot)) continue;
    found.add(slot);
    try {
      storage.removeItem(key);
    } catch {
      // The next sweep tries again.
    }
  }
}

/** The account database names on this device, listed where the browser can, else derived from `slots`. */
async function accountDatabaseNames(factory: IDBFactory, slots: ReadonlySet<string>): Promise<string[]> {
  if (typeof factory.databases === "function") {
    try {
      const listed = await factory.databases();
      return listed.flatMap((info) => (info.name === undefined ? [] : [info.name]));
    } catch {
      // Fall back to the known names below.
    }
  }
  return [...slots].flatMap((slot) => ACCOUNT_DATABASES.map((name) => `${name}@${slot}`));
}

/**
 * Deletes everything this page stored for an account that is not on the
 * device any more: its local and session keys and its IndexedDB databases.
 * The device keys and the known slots' data stay.
 */
export async function sweepForeignSlots(knownSlots: readonly string[]): Promise<void> {
  const known = new Set(knownSlots);
  const found = new Set<string>();
  sweepKeys(rawLocal(), known, found);
  sweepKeys(rawSession(), known, found);
  const factory = rawIndexedDb();
  if (factory === null) return;
  for (const name of await accountDatabaseNames(factory, found)) {
    const slot = SLOT_DATABASE_PATTERN.exec(name)?.[1];
    if (slot === undefined || known.has(slot)) continue;
    try {
      factory.deleteDatabase(name);
    } catch {
      // The next sweep tries again.
    }
  }
}

/**
 * Deletes everything this page stored for each slot in `slots`: its local and
 * session keys and its IndexedDB databases. Every other slot and the device
 * keys stay. Rejects when the browser refuses, so the caller can retry later.
 */
export async function purgeSlotStorage(slots: readonly string[]): Promise<void> {
  const purged = new Set(slots.filter(isSlot));
  if (purged.size === 0) return;
  for (const slot of purged) {
    removeSlotKeys(rawLocal(), slot);
    removeSlotKeys(rawSession(), slot);
  }
  const factory = rawIndexedDb();
  if (factory === null) return;
  const deletions: Promise<void>[] = [];
  for (const name of await accountDatabaseNames(factory, purged)) {
    const slot = SLOT_DATABASE_PATTERN.exec(name)?.[1];
    if (slot === undefined || !purged.has(slot)) continue;
    deletions.push(deleteDatabase(factory, name));
  }
  await Promise.all(deletions);
}

/**
 * Answers whether the slot mirror already names `slot` at storage `epoch`. When it does not,
 * it writes them and answers `false`; the caller then reloads the page once.
 */
export function correctSlotMirror(slot: string, epoch = 0): boolean {
  if (!isSlot(slot)) throw new Error("account_slot_invalid");
  const mirrored = readMirror();
  if (mirrored?.slot === slot && mirrored.epoch === epoch) return true;
  try {
    rawLocal()?.setItem(ACTIVE_SLOT_KEY, slotMirrorValue(slot, epoch));
  } catch {
    // The reload reads the mirror again; an unwritable store stays unbound.
  }
  return false;
}
