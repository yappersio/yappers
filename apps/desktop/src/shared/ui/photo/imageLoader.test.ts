import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import {
  IDLE_SNAPSHOT,
  createImageLoader,
  type ImageLoaderDeps,
  type ImageLoaderOptions,
  type LoadedImage,
} from "./imageLoader";

const OPTIONS: ImageLoaderOptions = {
  concurrency: 2,
  retryDelaysMs: [1_000, 2_000, 4_000],
  idleMs: 10_000,
  revokeGraceMs: 500,
  maxEntries: 3,
  maxBytes: 1_000_000,
};

interface Pending {
  args: string;
  resolve(value: LoadedImage | null): void;
  reject(error: Error): void;
}

/** A loader over a fake backend: each `load` waits until the test settles it. */
function rig(options: ImageLoaderOptions = OPTIONS) {
  const pending: Pending[] = [];
  let urls = 0;
  const created: string[] = [];
  const revoked: string[] = [];
  const deps: ImageLoaderDeps<string> = {
    load: (args) =>
      new Promise((resolve, reject) => {
        pending.push({ args, resolve, reject });
      }),
    createObjectUrl: () => {
      urls += 1;
      created.push(`blob:${urls}`);
      return `blob:${urls}`;
    },
    revokeObjectUrl: (url) => {
      revoked.push(url);
    },
  };
  const loader = createImageLoader<string>(deps, options);
  const picture = (tag: string): LoadedImage => ({ bytes: new Uint8Array([1, 2, 3]), mediaType: `image/${tag}` });
  /** Settles the oldest waiting load and lets the loader react. */
  async function settle(result: LoadedImage | null | Error): Promise<void> {
    const next = pending.shift();
    if (next === undefined) throw new Error("no load is waiting");
    if (result instanceof Error) next.reject(result);
    else next.resolve(result);
    await vi.advanceTimersByTimeAsync(0);
  }
  return { loader, pending, created, revoked, picture, settle };
}

beforeEach(() => {
  vi.useFakeTimers();
});

afterEach(() => {
  vi.useRealTimers();
});

describe("the image loader", () => {
  it("reloads newly available bytes at the same revision and ignores the superseded load", async () => {
    const { loader, pending, picture, settle } = rig();
    loader.retain("ada", "1", "ada");
    loader.invalidate("ada");
    expect(pending).toHaveLength(2);
    await settle(null);
    expect(loader.snapshot("ada").status).toBe("loading");
    await settle(picture("png"));
    expect(loader.snapshot("ada")).toEqual({ status: "ready", url: "blob:1" });
  });

  it("retries exhausted pending photos without reloading ready subjects", async () => {
    const { loader, pending, picture, settle } = rig({ ...OPTIONS, retryDelaysMs: [] });
    loader.retain("ada", "1", "ada");
    loader.retain("kenji", "1", "kenji");
    await settle(new Error("photo pending"));
    await settle(picture("png"));
    loader.retryPending();
    expect(pending.map((load) => load.args)).toEqual(["ada"]);
    await settle(picture("webp"));
    expect(loader.snapshot("ada").status).toBe("ready");
    expect(loader.snapshot("kenji").url).toBe("blob:1");
  });

  it("loads an entry once per version, however many places show it", async () => {
    const { loader, pending, created, picture, settle } = rig();
    const first = loader.retain("ada", "1", "ada");
    const second = loader.retain("ada", "1", "ada");
    expect(pending).toHaveLength(1);
    expect(loader.snapshot("ada")).toEqual({ status: "loading", url: null });

    await settle(picture("png"));
    expect(loader.snapshot("ada")).toEqual({ status: "ready", url: "blob:1" });
    expect(created).toEqual(["blob:1"]);

    // A third view finds it ready and asks for nothing.
    loader.retain("ada", "1", "ada");
    expect(pending).toHaveLength(0);
    first();
    second();
  });

  it("keeps the old picture on screen while a newer version loads, then revokes it", async () => {
    const { loader, pending, revoked, picture, settle } = rig();
    loader.retain("ada", "1", "ada");
    await settle(picture("png"));

    loader.retain("ada", "2", "ada");
    expect(loader.snapshot("ada")).toEqual({ status: "loading", url: "blob:1" });
    expect(pending).toHaveLength(1);

    await settle(picture("webp"));
    expect(loader.snapshot("ada")).toEqual({ status: "ready", url: "blob:2" });
    // The replaced URL stays valid for the views that have not switched yet.
    expect(revoked).toEqual([]);
    await vi.advanceTimersByTimeAsync(OPTIONS.revokeGraceMs);
    expect(revoked).toEqual(["blob:1"]);
  });

  it("shows nothing for a subject that has no picture, and drops a photo that was removed", async () => {
    const { loader, revoked, picture, settle } = rig();
    loader.retain("ada", "1", "ada");
    await settle(null);
    expect(loader.snapshot("ada")).toEqual({ status: "none", url: null });

    loader.retain("ada", "2", "ada");
    await settle(picture("png"));
    loader.retain("ada", "3", "ada");
    await settle(null);
    expect(loader.snapshot("ada")).toEqual({ status: "none", url: null });
    await vi.advanceTimersByTimeAsync(OPTIONS.revokeGraceMs);
    expect(revoked).toEqual(["blob:1"]);
  });

  it("ignores a load a newer version overtook, and loads the newer one", async () => {
    const { loader, pending, created, picture, settle } = rig();
    loader.retain("ada", "1", "ada");
    loader.retain("ada", "2", "ada");
    expect(pending).toHaveLength(2);

    // The older load answers last-but-one: its picture must not show.
    await settle(picture("old"));
    expect(created).toEqual([]);
    expect(loader.snapshot("ada").status).toBe("loading");
    await settle(picture("new"));
    expect(created).toEqual(["blob:1"]);
    expect(loader.snapshot("ada")).toEqual({ status: "ready", url: "blob:1" });
  });

  it("retries a failed load after growing delays while something shows it", async () => {
    const { loader, pending, picture, settle } = rig();
    loader.retain("ada", "1", "ada");
    await settle(new Error("offline"));
    expect(loader.snapshot("ada").status).toBe("failed");
    expect(pending).toHaveLength(0);

    await vi.advanceTimersByTimeAsync(999);
    expect(pending).toHaveLength(0);
    await vi.advanceTimersByTimeAsync(1);
    expect(pending).toHaveLength(1);
    await settle(new Error("offline"));

    await vi.advanceTimersByTimeAsync(2_000);
    expect(pending).toHaveLength(1);
    await settle(new Error("offline"));

    await vi.advanceTimersByTimeAsync(4_000);
    expect(pending).toHaveLength(1);
    await settle(picture("png"));
    expect(loader.snapshot("ada")).toEqual({ status: "ready", url: "blob:1" });
    // Nothing more is asked once it has loaded.
    await vi.advanceTimersByTimeAsync(60_000);
    expect(pending).toHaveLength(0);
  });

  it("gives up after the last delay, and a new caller asks again", async () => {
    const { loader, pending, picture, settle } = rig();
    loader.retain("ada", "1", "ada");
    await settle(new Error("no"));
    for (const delay of OPTIONS.retryDelaysMs) {
      await vi.advanceTimersByTimeAsync(delay);
      await settle(new Error("no"));
    }
    expect(loader.snapshot("ada").status).toBe("failed");
    await vi.advanceTimersByTimeAsync(600_000);
    expect(pending).toHaveLength(0);

    loader.retain("ada", "1", "ada");
    expect(pending).toHaveLength(1);
    await settle(picture("png"));
    expect(loader.snapshot("ada").status).toBe("ready");
  });

  it("stops retrying once nothing shows the entry, and resumes when something does", async () => {
    const { loader, pending, settle } = rig();
    const release = loader.retain("ada", "1", "ada");
    await settle(new Error("offline"));
    release();
    await vi.advanceTimersByTimeAsync(3_000);
    expect(pending).toHaveLength(0);

    loader.retain("ada", "1", "ada");
    expect(pending).toHaveLength(1);
  });

  it("drops an entry nothing shows after the idle time, revoking its URL; showing it again keeps it", async () => {
    const { loader, revoked, picture, settle } = rig();
    const release = loader.retain("ada", "1", "ada");
    await settle(picture("png"));
    release();
    await vi.advanceTimersByTimeAsync(OPTIONS.idleMs - 1);
    expect(loader.size()).toBe(1);

    const again = loader.retain("ada", "1", "ada");
    await vi.advanceTimersByTimeAsync(OPTIONS.idleMs * 3);
    expect(loader.size()).toBe(1);
    expect(revoked).toEqual([]);

    again();
    await vi.advanceTimersByTimeAsync(OPTIONS.idleMs);
    expect(loader.size()).toBe(0);
    expect(revoked).toEqual(["blob:1"]);
    expect(loader.snapshot("ada")).toEqual(IDLE_SNAPSHOT);
  });

  it("releases only once per retain", async () => {
    const { loader, picture, settle } = rig();
    const first = loader.retain("ada", "1", "ada");
    loader.retain("ada", "1", "ada");
    await settle(picture("png"));
    first();
    first();
    await vi.advanceTimersByTimeAsync(OPTIONS.idleMs * 2);
    // The second view still shows it.
    expect(loader.size()).toBe(1);
  });

  it("runs a few loads at once and starts the next as one ends", async () => {
    const { loader, pending, picture, settle } = rig();
    for (const id of ["a", "b", "c", "d"]) loader.retain(id, "1", id);
    expect(pending.map((load) => load.args)).toEqual(["a", "b"]);
    await settle(picture("png"));
    expect(pending.map((load) => load.args)).toEqual(["b", "c"]);
    await settle(picture("png"));
    await settle(picture("png"));
    expect(pending.map((load) => load.args)).toEqual(["d"]);
  });

  it("keeps a bounded number of entries by dropping the idle ones, never a shown one", async () => {
    const { loader, revoked, picture, settle } = rig();
    const releaseA = loader.retain("a", "1", "a");
    loader.retain("b", "1", "b");
    loader.retain("c", "1", "c");
    await settle(picture("png"));
    await settle(picture("png"));
    await settle(picture("png"));
    releaseA();

    loader.retain("d", "1", "d");
    expect(loader.size()).toBe(3);
    expect(loader.snapshot("a")).toEqual(IDLE_SNAPSHOT);
    expect(revoked).toEqual(["blob:1"]);
    expect(loader.snapshot("b").status).toBe("ready");

    // Everything left is shown: the cap gives way rather than drop a shown entry.
    loader.retain("e", "1", "e");
    expect(loader.size()).toBe(4);
  });

  it("evicts unretained pictures over the approximate byte budget and revokes their URL", async () => {
    const { loader, revoked, picture, settle } = rig({ ...OPTIONS, maxEntries: 10, maxBytes: 10 });
    const six = (tag: string): LoadedImage => ({ bytes: new Uint8Array(6), mediaType: `image/${tag}` });
    const releaseA = loader.retain("a", "1", "a");
    loader.retain("b", "1", "b");
    await settle(six("png"));
    await settle(six("png"));
    expect(loader.snapshot("a").status).toBe("ready");
    expect(loader.snapshot("b").status).toBe("ready");
    releaseA();
    // The final release trims the over-budget cache immediately, without waiting for idle.
    expect(loader.snapshot("a")).toEqual(IDLE_SNAPSHOT);
    expect(revoked).toEqual(["blob:1"]);
    loader.retain("c", "1", "c");
    expect(loader.snapshot("a")).toEqual(IDLE_SNAPSHOT);
    expect(revoked).toEqual(["blob:1"]);
    expect(loader.snapshot("b").status).toBe("ready");
    await settle(six("png"));
    expect(loader.snapshot("b").status).toBe("ready");
    expect(loader.snapshot("c").status).toBe("ready");
  });

  it("clears every entry and revokes every URL", async () => {
    const { loader, revoked, picture, settle } = rig();
    loader.retain("a", "1", "a");
    loader.retain("b", "1", "b");
    await settle(picture("png"));
    await settle(picture("png"));
    loader.clear();
    expect(loader.size()).toBe(0);
    expect(revoked.sort()).toEqual(["blob:1", "blob:2"]);
  });

  it("ignores a load that finishes after its entry was dropped", async () => {
    const { loader, created, picture, settle } = rig();
    loader.retain("a", "1", "a");
    loader.clear();
    await settle(picture("png"));
    expect(created).toEqual([]);
    expect(loader.snapshot("a")).toEqual(IDLE_SNAPSHOT);
  });

  it("tells subscribers when an entry changes, and stops after they leave", async () => {
    const { loader, picture, settle } = rig();
    const listener = vi.fn();
    const leave = loader.subscribe("ada", listener);
    loader.retain("ada", "1", "ada");
    expect(listener).toHaveBeenCalledTimes(1);
    await settle(picture("png"));
    expect(listener).toHaveBeenCalledTimes(2);
    leave();
    loader.retain("ada", "2", "ada");
    expect(listener).toHaveBeenCalledTimes(2);
  });
});
