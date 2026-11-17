import { afterEach, describe, expect, it } from "vitest";

import { APPEARANCE_STORAGE_KEY, DEFAULT_APPEARANCE, type AppearanceDocument } from "./appearanceSchema";
import { readAppearanceWithState, writeAppearance } from "./appearanceStorage";
import { LOOK_SEED_KEY } from "../../shared/storage/scopedStorage";

class MemoryStorage implements Storage {
  readonly items = new Map<string, string>();
  failWrites = false;
  get length(): number {
    return this.items.size;
  }
  key(index: number): string | null {
    return [...this.items.keys()][index] ?? null;
  }
  getItem(key: string): string | null {
    return this.items.get(key) ?? null;
  }
  setItem(key: string, value: string): void {
    if (this.failWrites) throw new Error("QuotaExceededError");
    this.items.set(key, value);
  }
  removeItem(key: string): void {
    this.items.delete(key);
  }
  clear(): void {
    this.items.clear();
  }
}

const relay: AppearanceDocument = { ...DEFAULT_APPEARANCE, selection: { kind: "fixed", look: "relay-dark" } };

const originalLocalStorage = Object.getOwnPropertyDescriptor(globalThis, "localStorage");
afterEach(() => {
  if (originalLocalStorage === undefined) delete (globalThis as { localStorage?: Storage }).localStorage;
  else Object.defineProperty(globalThis, "localStorage", originalLocalStorage);
});

function withDeviceStorage(device: MemoryStorage): void {
  Object.defineProperty(globalThis, "localStorage", { value: device, configurable: true, writable: true });
}

describe("appearance storage", () => {
  it("a first run gets the defaults, written back", () => {
    const storage = new MemoryStorage();
    storage.setItem("hub.locale.v1", "tr");
    expect(readAppearanceWithState(storage)).toEqual({ document: DEFAULT_APPEARANCE, fresh: true });
    expect(storage.getItem(APPEARANCE_STORAGE_KEY)).toBe(JSON.stringify(DEFAULT_APPEARANCE));
    expect(storage.getItem("hub.locale.v1")).toBe("tr");
  });

  it("reads a stored document", () => {
    const storage = new MemoryStorage();
    writeAppearance(relay, storage);
    expect(readAppearanceWithState(storage)).toEqual({ document: relay, fresh: false });
  });

  it("adopts a new account's look seed once, then deletes it", () => {
    const device = new MemoryStorage();
    device.setItem(LOOK_SEED_KEY, JSON.stringify(relay));
    withDeviceStorage(device);
    const storage = new MemoryStorage();
    expect(readAppearanceWithState(storage)).toEqual({ document: relay, fresh: false });
    expect(device.getItem(LOOK_SEED_KEY)).toBeNull();
    expect(readAppearanceWithState(storage)).toEqual({ document: relay, fresh: false });
  });

  it("deletes an unusable look seed too", () => {
    const device = new MemoryStorage();
    device.setItem(LOOK_SEED_KEY, "{not json");
    withDeviceStorage(device);
    const storage = new MemoryStorage();
    expect(readAppearanceWithState(storage)).toEqual({ document: DEFAULT_APPEARANCE, fresh: true });
    expect(device.getItem(LOOK_SEED_KEY)).toBeNull();
  });

  it("deletes a stale seed when the account already has a look", () => {
    const device = new MemoryStorage();
    device.setItem(LOOK_SEED_KEY, JSON.stringify(relay));
    withDeviceStorage(device);
    const storage = new MemoryStorage();
    writeAppearance(DEFAULT_APPEARANCE, storage);
    expect(readAppearanceWithState(storage).document).toEqual(DEFAULT_APPEARANCE);
    expect(device.getItem(LOOK_SEED_KEY)).toBeNull();
  });

  it("replaces an invalid or oversized document with the defaults and writes them back", () => {
    for (const stored of ["{not json", JSON.stringify({ ...relay, extra: true }), `${" ".repeat(2_050)}{}`]) {
      const storage = new MemoryStorage();
      storage.setItem(APPEARANCE_STORAGE_KEY, stored);
      expect(readAppearanceWithState(storage).document).toEqual(DEFAULT_APPEARANCE);
      expect(storage.getItem(APPEARANCE_STORAGE_KEY)).toBe(JSON.stringify(DEFAULT_APPEARANCE));
    }
  });

  it("never throws: a failing write reports false and keeps nothing half-written", () => {
    const storage = new MemoryStorage();
    storage.failWrites = true;
    expect(writeAppearance(relay, storage)).toBe(false);
    expect(readAppearanceWithState(storage).document).toEqual(DEFAULT_APPEARANCE);
  });
});
