import { afterEach, describe, expect, it, vi } from "vitest";

import { memoryStorage, useSlot } from "../../test/scopedStorage";

const SLOT_A = "0123456789abcdef";
const SLOT_B = "fedcba9876543210";

type ScopedStorage = typeof import("./scopedStorage");

/** Re-imports the module, which reads the slot mirror at import. */
async function load(): Promise<ScopedStorage> {
  vi.resetModules();
  return import("./scopedStorage");
}

/** A fake `indexedDB` that lists `names` and records deletions. */
function fakeIndexedDb(names: string[], listable = true) {
  const deleted: string[] = [];
  const factory = {
    deleteDatabase: (name: string) => {
      deleted.push(name);
      return {} as IDBOpenDBRequest;
    },
    ...(listable ? { databases: async () => names.map((name) => ({ name, version: 1 })) } : {}),
  };
  vi.stubGlobal("indexedDB", factory);
  return deleted;
}

/** A fake `indexedDB` whose deletes settle and are recorded. */
function fakeDeletingIndexedDb(names: string[]) {
  const deleted: string[] = [];
  const factory = {
    deleteDatabase(name: string) {
      deleted.push(name);
      const request: Record<string, unknown> = { error: null };
      queueMicrotask(() => (request.onsuccess as (() => void) | undefined)?.());
      return request as unknown as IDBOpenDBRequest;
    },
    databases: async () => names.map((name) => ({ name, version: 1 })),
  };
  vi.stubGlobal("indexedDB", factory);
  return deleted;
}

afterEach(() => {
  vi.unstubAllGlobals();
});

describe("account storage", () => {
  it("stores under the open slot, hides it from another slot, and clears only its own slot", async () => {
    const local = useSlot(SLOT_A);
    let scoped = await load();
    scoped.accountStorage.setItem("hub.appearance.sample", "a-look");
    expect(local.getItem(`a.${SLOT_A}.hub.appearance.sample`)).toBe("a-look");
    expect(local.getItem("hub.appearance.sample")).toBeNull();
    expect(scoped.accountStorage.getItem("hub.appearance.sample")).toBe("a-look");

    local.setItem(scoped.ACTIVE_SLOT_KEY, SLOT_B);
    scoped = await load();
    expect(scoped.accountStorage.getItem("hub.appearance.sample")).toBeNull();
    scoped.accountStorage.setItem("hub.other", "b");
    scoped.accountStorage.clear();
    expect(local.getItem(`a.${SLOT_B}.hub.other`)).toBeNull();
    expect(local.getItem(`a.${SLOT_A}.hub.appearance.sample`)).toBe("a-look");
    expect(local.getItem(scoped.ACTIVE_SLOT_KEY)).toBe(SLOT_B);
  });

  it("lists only the open slot's keys", async () => {
    const local = useSlot(SLOT_A);
    local.setItem(`a.${SLOT_B}.foreign`, "x");
    local.setItem("hub.locale.v1", "tr");
    const { accountStorage } = await load();
    accountStorage.setItem("one", "1");
    accountStorage.setItem("two", "2");
    expect(accountStorage.length).toBe(2);
    expect([accountStorage.key(0), accountStorage.key(1)].sort()).toEqual(["one", "two"]);
    expect(accountStorage.key(2)).toBeNull();
  });

  it("scopes session storage the same way", async () => {
    useSlot(SLOT_A);
    const session = memoryStorage();
    vi.stubGlobal("sessionStorage", session);
    const { accountSessionStorage } = await load();
    accountSessionStorage.setItem("restore", "1");
    expect(session.getItem(`a.${SLOT_A}.restore`)).toBe("1");
    expect(session.getItem("restore")).toBeNull();
  });

  it("reads nothing and writes nothing without a slot", async () => {
    const local = memoryStorage();
    local.setItem("hub.appearance.sample", "shared");
    vi.stubGlobal("localStorage", local);
    const { accountStorage, accountSessionStorage, currentSlot } = await load();
    expect(currentSlot()).toBeNull();
    expect(accountStorage.getItem("hub.appearance.sample")).toBeNull();
    accountStorage.setItem("hub.appearance.sample", "new");
    accountSessionStorage.setItem("hub.appearance.sample", "new");
    expect(local.length).toBe(1);
    expect(local.getItem("hub.appearance.sample")).toBe("shared");
    expect(accountStorage.length).toBe(0);
  });

  it.each(["0123456789abcde", "0123456789ABCDEF", "../x", "0123456789abcdef0", ""])(
    "treats the mirror value %j as absent",
    async (value) => {
      const local = useSlot(value);
      const { accountStorage, currentSlot, accountDatabaseName } = await load();
      expect(currentSlot()).toBeNull();
      accountStorage.setItem("key", "value");
      expect(local.length).toBe(1);
      expect(() => accountDatabaseName("hub-art-cache")).toThrow();
    },
  );

  it("stays unbound when the browser refuses storage", async () => {
    vi.stubGlobal("localStorage", {
      getItem: () => {
        throw new Error("denied");
      },
    });
    const { accountStorage, currentSlot } = await load();
    expect(currentSlot()).toBeNull();
    expect(accountStorage.getItem("key")).toBeNull();
    expect(accountStorage.length).toBe(0);
  });

  it("passes a refusal through to the store once bound, as the browser's storage does", async () => {
    const local = useSlot(SLOT_A);
    const { accountStorage } = await load();
    local.setItem = () => {
      throw new Error("quota");
    };
    expect(() => accountStorage.setItem("key", "value")).toThrow("quota");
  });
});

describe("a slot moved to a fresh namespace (never-brick D03)", () => {
  it("never reads the old account's keys or databases", async () => {
    const local = useSlot(SLOT_A);
    local.setItem(`a.${SLOT_A}.draft`, "old account's draft");
    useSlot(`${SLOT_A}:1`, local);
    const storage = await load();
    expect(storage.currentSlot()).toBe(SLOT_A);
    expect(storage.accountStorage.getItem("draft")).toBeNull();
    storage.accountStorage.setItem("draft", "new");
    expect(local.getItem(`a.${SLOT_A}~1.draft`)).toBe("new");
    expect(local.getItem(`a.${SLOT_A}.draft`)).toBe("old account's draft");
    expect(storage.accountDatabaseName("hub-art-cache")).toBe(`hub-art-cache@${SLOT_A}~1`);
    // An epoch-0 key that looks like a namespace stays apart from it.
    local.setItem(`a.${SLOT_A}.e1.draft`, "an epoch-0 key");
    expect(storage.accountStorage.getItem("draft")).toBe("new");
    // A purge of the slot takes every namespace.
    await storage.purgeSlotStorage([SLOT_A]);
    expect(local.getItem(`a.${SLOT_A}~1.draft`)).toBeNull();
    expect(local.getItem(`a.${SLOT_A}.draft`)).toBeNull();
    expect(storage.correctSlotMirror(SLOT_A, 1)).toBe(true);
    expect(storage.correctSlotMirror(SLOT_A, 2)).toBe(false);
    expect(local.getItem("yappers.active-slot.v1")).toBe(`${SLOT_A}:2`);
  });
});

describe("account databases", () => {
  it("names a database per slot and refuses without one", async () => {
    useSlot(SLOT_A);
    const a = (await load()).accountDatabaseName("hub-art-cache");
    useSlot(SLOT_B);
    const b = (await load()).accountDatabaseName("hub-art-cache");
    expect(a).toBe(`hub-art-cache@${SLOT_A}`);
    expect(b).toBe(`hub-art-cache@${SLOT_B}`);
    vi.stubGlobal("localStorage", memoryStorage());
    const unbound = await load();
    expect(() => unbound.accountDatabaseName("hub-art-cache")).toThrow("account_storage_unbound");
  });
});

describe("the foreign slot sweep", () => {
  it("removes an unknown slot's local keys, session keys and databases and keeps the rest", async () => {
    const local = useSlot(SLOT_A);
    const session = memoryStorage();
    vi.stubGlobal("sessionStorage", session);
    local.setItem(`a.${SLOT_A}.hub.appearance.sample`, "a");
    local.setItem(`a.${SLOT_B}.hub.appearance.sample`, "b");
    local.setItem("hub.locale.v1", "tr");
    local.setItem("hub.mobile.haptics.v1", "false");
    local.setItem("hub.voice.pushToTalkShortcut.v1", "{}");
    session.setItem(`a.${SLOT_A}.restore`, "a");
    session.setItem(`a.${SLOT_B}.restore`, "b");
    const deleted = fakeIndexedDb([
      `hub-art-cache@${SLOT_A}`,
      `hub-art-cache@${SLOT_B}`,
      `yappers-device-inbox@${SLOT_B}`,
      "unrelated",
    ]);
    const { sweepForeignSlots, ACTIVE_SLOT_KEY } = await load();
    await sweepForeignSlots([SLOT_A]);
    expect(local.getItem(`a.${SLOT_B}.hub.appearance.sample`)).toBeNull();
    expect(session.getItem(`a.${SLOT_B}.restore`)).toBeNull();
    expect(local.getItem(`a.${SLOT_A}.hub.appearance.sample`)).toBe("a");
    expect(session.getItem(`a.${SLOT_A}.restore`)).toBe("a");
    expect(local.getItem("hub.locale.v1")).toBe("tr");
    expect(local.getItem("hub.mobile.haptics.v1")).toBe("false");
    expect(local.getItem("hub.voice.pushToTalkShortcut.v1")).toBe("{}");
    expect(local.getItem(ACTIVE_SLOT_KEY)).toBe(SLOT_A);
    expect(deleted.sort()).toEqual([`hub-art-cache@${SLOT_B}`, `yappers-device-inbox@${SLOT_B}`]);
  });

  it("deletes the known databases of a foreign slot where databases cannot be listed", async () => {
    const local = useSlot(SLOT_A);
    local.setItem(`a.${SLOT_B}.hub.appearance.sample`, "b");
    const deleted = fakeIndexedDb([], false);
    const { sweepForeignSlots } = await load();
    await sweepForeignSlots([SLOT_A]);
    expect(deleted.sort()).toEqual([
      `hub-art-cache@${SLOT_B}`,
      `hub-managed-backgrounds-v1@${SLOT_B}`,
      `yappers-device-inbox@${SLOT_B}`,
    ]);
  });
});

describe("a slot's page storage purge", () => {
  it("removes only the listed slot's local, session and database data", async () => {
    const local = useSlot(SLOT_A);
    const session = memoryStorage();
    vi.stubGlobal("sessionStorage", session);
    local.setItem(`a.${SLOT_A}.hub.appearance.sample`, "a");
    local.setItem(`a.${SLOT_B}.hub.appearance.sample`, "b");
    local.setItem("hub.locale.v1", "tr");
    local.setItem("hub.mobile.haptics.v1", "false");
    session.setItem(`a.${SLOT_A}.restore`, "a");
    session.setItem(`a.${SLOT_B}.restore`, "b");
    const deleted = fakeDeletingIndexedDb([
      `hub-art-cache@${SLOT_A}`,
      `hub-art-cache@${SLOT_B}`,
      `yappers-device-inbox@${SLOT_A}`,
      "unrelated",
    ]);
    const { purgeSlotStorage } = await load();

    await purgeSlotStorage([SLOT_A]);

    expect(local.getItem(`a.${SLOT_A}.hub.appearance.sample`)).toBeNull();
    expect(session.getItem(`a.${SLOT_A}.restore`)).toBeNull();
    expect(local.getItem(`a.${SLOT_B}.hub.appearance.sample`)).toBe("b");
    expect(session.getItem(`a.${SLOT_B}.restore`)).toBe("b");
    expect(local.getItem("hub.locale.v1")).toBe("tr");
    expect(local.getItem("hub.mobile.haptics.v1")).toBe("false");
    expect(deleted.sort()).toEqual([
      `hub-art-cache@${SLOT_A}`,
      `yappers-device-inbox@${SLOT_A}`,
    ]);
  });

  it("deletes the known databases of a slot where databases cannot be listed", async () => {
    useSlot(SLOT_A);
    const deleted: string[] = [];
    vi.stubGlobal("indexedDB", {
      deleteDatabase: (name: string) => {
        deleted.push(name);
        const request: Record<string, unknown> = { error: null };
        queueMicrotask(() => (request.onsuccess as (() => void) | undefined)?.());
        return request as unknown as IDBOpenDBRequest;
      },
    });
    const { purgeSlotStorage } = await load();

    await purgeSlotStorage([SLOT_B]);

    expect(deleted.sort()).toEqual([
      `hub-art-cache@${SLOT_B}`,
      `hub-managed-backgrounds-v1@${SLOT_B}`,
      `yappers-device-inbox@${SLOT_B}`,
    ]);
  });

  it("closes this page's own handle and retries a blocked delete", async () => {
    useSlot(SLOT_A);
    const name = `hub-art-cache@${SLOT_A}`;
    const close = vi.fn();
    const database = { name, close } as unknown as IDBDatabase;
    const openRequest = {
      result: database,
      addEventListener: (type: string, listener: () => void) => {
        if (type === "success") queueMicrotask(listener);
      },
    } as unknown as IDBOpenDBRequest;
    const deleted: string[] = [];
    vi.stubGlobal("indexedDB", {
      open: () => openRequest,
      deleteDatabase: (databaseName: string) => {
        deleted.push(databaseName);
        const request: Record<string, unknown> = { error: null };
        const first = deleted.length === 1;
        queueMicrotask(() => {
          if (first) (request.onblocked as (() => void) | undefined)?.();
          else (request.onsuccess as (() => void) | undefined)?.();
        });
        return request as unknown as IDBOpenDBRequest;
      },
      databases: async () => [{ name, version: 1 }],
    });
    const { openAccountDatabase, purgeSlotStorage } = await load();

    openAccountDatabase("hub-art-cache", 1);
    await Promise.resolve();
    await purgeSlotStorage([SLOT_A]);

    expect(close).toHaveBeenCalledTimes(1);
    expect(deleted).toEqual([name, name]);
  });
});

describe("device storage", () => {
  it("keeps the device's keys unprefixed, the same under every account", async () => {
    const local = useSlot(SLOT_A);
    const a = await load();
    a.deviceStorage.setItem(a.VOICE_SHORTCUT_KEY, "KeyV");
    expect(local.getItem("hub.voice.pushToTalkShortcut.v1")).toBe("KeyV");
    useSlot(SLOT_B, local);
    const b = await load();
    expect(b.deviceStorage.getItem(b.VOICE_SHORTCUT_KEY)).toBe("KeyV");
    expect(b.accountStorage.getItem("hub.voice.pushToTalkShortcut.v1")).toBeNull();
  });
});

describe("the slot mirror", () => {
  it("answers whether it already names the slot and corrects it once", async () => {
    const local = useSlot(SLOT_A);
    const { correctSlotMirror, ACTIVE_SLOT_KEY } = await load();
    expect(correctSlotMirror(SLOT_A)).toBe(true);
    expect(correctSlotMirror(SLOT_B)).toBe(false);
    expect(local.getItem(ACTIVE_SLOT_KEY)).toBe(SLOT_B);
    expect(correctSlotMirror(SLOT_B)).toBe(true);
    expect(() => correctSlotMirror("NOT-A-SLOT")).toThrow();
  });
});
