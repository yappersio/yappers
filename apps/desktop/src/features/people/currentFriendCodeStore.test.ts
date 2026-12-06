import { describe, expect, it, vi } from "vitest";

import type { CurrentFriendShortCodeResponse } from "../../bridge/shortCodesBridge";
import { createCurrentFriendCodeCache } from "./currentFriendCodeStore";

const AYLA = "a".repeat(64);
const MERT = "b".repeat(64);
const CODE = "4XH2K-9MQ7R";

function deferred<T>() {
  let resolve!: (value: T) => void;
  let reject!: (error: unknown) => void;
  const promise = new Promise<T>((yes, no) => { resolve = yes; reject = no; });
  return { promise, resolve, reject };
}

describe("the identity strip's local friend-code cache", () => {
  it("shares a local peek and never creates or publishes a missing code while reading", async () => {
    const answer = deferred<CurrentFriendShortCodeResponse>();
    const peek = vi.fn(() => answer.promise);
    const create = vi.fn(async () => ({ code: CODE }));
    const cache = createCurrentFriendCodeCache({ peek, create });
    const first = cache.read(AYLA);
    const second = cache.read(AYLA);
    expect(peek).toHaveBeenCalledTimes(1);
    answer.resolve({ accountId: AYLA, code: null });
    await Promise.all([first, second]);
    await cache.read(AYLA);
    expect(cache.store.getState().entry).toEqual({ accountId: AYLA, phase: "ready", code: null });
    expect(create).not.toHaveBeenCalled();
    expect(peek).toHaveBeenCalledTimes(1);
  });

  it("drops an old answer after A to B to A rather than accepting it by account id alone", async () => {
    const requests: ReturnType<typeof deferred<CurrentFriendShortCodeResponse>>[] = [];
    const cache = createCurrentFriendCodeCache({ peek: () => {
      const request = deferred<CurrentFriendShortCodeResponse>(); requests.push(request); return request.promise;
    } });
    const old = cache.read(AYLA);
    const other = cache.read(MERT);
    const current = cache.read(AYLA);
    requests[2].resolve({ accountId: AYLA, code: "9ZZZZ-00000" });
    await current;
    requests[0].resolve({ accountId: AYLA, code: CODE });
    requests[1].resolve({ accountId: MERT, code: "7777M-MMMMM" });
    await Promise.all([old, other]);
    expect(cache.store.getState().entry).toEqual({ accountId: AYLA, phase: "ready", code: "9ZZZZ-00000" });
  });

  it("can replace a pending peek after rotation without letting its older answer win", async () => {
    const requests = [deferred<CurrentFriendShortCodeResponse>(), deferred<CurrentFriendShortCodeResponse>()];
    const peek = vi.fn().mockReturnValueOnce(requests[0].promise).mockReturnValueOnce(requests[1].promise);
    const cache = createCurrentFriendCodeCache({ peek });
    const old = cache.read(AYLA);
    const fresh = cache.read(AYLA, true);
    requests[1].resolve({ accountId: AYLA, code: "9ZZZZ-00000" });
    await fresh;
    requests[0].resolve({ accountId: AYLA, code: CODE });
    await old;
    expect(cache.store.getState().entry).toMatchObject({ code: "9ZZZZ-00000" });
  });

  it("keeps a read failure for explicit Retry, without creating a code", async () => {
    const peek = vi.fn().mockRejectedValueOnce({ code: "short_code_failed" })
      .mockResolvedValueOnce({ accountId: AYLA, code: CODE });
    const create = vi.fn();
    const cache = createCurrentFriendCodeCache({ peek, create });
    await cache.read(AYLA);
    expect(cache.store.getState().entry).toMatchObject({ phase: "failed", action: "peek" });
    await cache.read(AYLA);
    expect(peek).toHaveBeenCalledTimes(1);
    await cache.read(AYLA, true);
    expect(cache.store.getState().entry).toMatchObject({ phase: "ready", code: CODE });
    expect(create).not.toHaveBeenCalled();
  });

  it("rejects an answer for another account instead of exposing it or waiting forever", async () => {
    const cache = createCurrentFriendCodeCache({ peek: async () => ({ accountId: MERT, code: CODE }) });
    await cache.read(AYLA);
    expect(cache.store.getState().entry).toMatchObject({ accountId: AYLA, phase: "failed", action: "peek" });
    expect(cache.store.getState().entry).not.toHaveProperty("code");
  });
});

describe("the explicit Get a friend code action", () => {
  it("creates once after a press, then adopts only a code validated for the current account", async () => {
    const creation = deferred<{ code: string }>();
    const create = vi.fn(() => creation.promise);
    const adopted = vi.fn();
    const peek = vi.fn().mockResolvedValueOnce({ accountId: AYLA, code: null })
      .mockResolvedValueOnce({ accountId: AYLA, code: null })
      .mockResolvedValueOnce({ accountId: AYLA, code: CODE });
    const cache = createCurrentFriendCodeCache({ peek, create, adopted });
    await cache.read(AYLA);
    const first = cache.get(AYLA, () => true);
    await Promise.resolve();
    expect(await cache.get(AYLA, () => true)).toBe("stale");
    expect(create).toHaveBeenCalledTimes(1);
    creation.resolve({ code: CODE });
    await expect(first).resolves.toBe("ready");
    expect(adopted).toHaveBeenCalledExactlyOnceWith(AYLA, CODE);
  });

  it("does not publish when another view already created the code before the press", async () => {
    const peek = vi.fn().mockResolvedValueOnce({ accountId: AYLA, code: null })
      .mockResolvedValueOnce({ accountId: AYLA, code: CODE });
    const create = vi.fn();
    const cache = createCurrentFriendCodeCache({ peek, create });
    await cache.read(AYLA);
    await expect(cache.get(AYLA, () => true)).resolves.toBe("ready");
    expect(create).not.toHaveBeenCalled();
  });

  it("rechecks screen sharing after the account peek and before publication", async () => {
    const delayed = deferred<CurrentFriendShortCodeResponse>();
    const peek = vi.fn().mockResolvedValueOnce({ accountId: AYLA, code: null })
      .mockReturnValueOnce(delayed.promise);
    const create = vi.fn();
    const cache = createCurrentFriendCodeCache({ peek, create });
    await cache.read(AYLA);
    let allowed = true;
    const result = cache.get(AYLA, () => allowed);
    allowed = false;
    delayed.resolve({ accountId: AYLA, code: null });
    await expect(result).resolves.toBe("stale");
    expect(create).not.toHaveBeenCalled();
    expect(cache.store.getState().entry).toMatchObject({ phase: "ready", code: null });
  });

  it("drops a creation result when the account changes while it is pending", async () => {
    const creation = deferred<{ code: string }>();
    const peek = vi.fn().mockResolvedValueOnce({ accountId: AYLA, code: null })
      .mockResolvedValueOnce({ accountId: AYLA, code: null })
      .mockResolvedValueOnce({ accountId: MERT, code: "7777M-MMMMM" });
    const adopted = vi.fn();
    const cache = createCurrentFriendCodeCache({ peek, adopted, create: () => creation.promise });
    await cache.read(AYLA);
    const result = cache.get(AYLA, () => true);
    await Promise.resolve();
    await cache.read(MERT);
    creation.resolve({ code: CODE });
    await expect(result).resolves.toBe("stale");
    expect(adopted).not.toHaveBeenCalled();
    expect(cache.store.getState().entry).toMatchObject({ accountId: MERT, code: "7777M-MMMMM" });
  });
});

it("revalidates a shown code after expiry or native renewal without publishing", async () => {
  const peek = vi.fn().mockResolvedValueOnce({ accountId: AYLA, code: CODE })
    .mockResolvedValueOnce({ accountId: AYLA, code: null })
    .mockResolvedValueOnce({ accountId: AYLA, code: "9ZZZZ-00000" });
  const create = vi.fn();
  const cache = createCurrentFriendCodeCache({ peek, create });
  await cache.read(AYLA);
  await cache.read(AYLA, true);
  expect(cache.store.getState().entry).toMatchObject({ phase: "ready", code: null });
  await cache.read(AYLA, true);
  expect(cache.store.getState().entry).toMatchObject({ phase: "ready", code: "9ZZZZ-00000" });
  expect(create).not.toHaveBeenCalled();
});

it("keeps the known code on screen while it refreshes and when a refresh fails", async () => {
  const refresh = deferred<CurrentFriendShortCodeResponse>();
  const peek = vi.fn().mockResolvedValueOnce({ accountId: AYLA, code: CODE })
    .mockReturnValueOnce(refresh.promise)
    .mockRejectedValueOnce({ code: "short_code_failed" });
  const cache = createCurrentFriendCodeCache({ peek, create: vi.fn() });
  const phases: string[] = [];
  cache.store.subscribe((state) => phases.push(`${state.entry?.phase}`));
  await cache.read(AYLA);
  expect(phases).toEqual(["loading", "ready"]);
  const refreshing = cache.read(AYLA, true);
  // The refresh in flight shows the code, never "loading" again.
  expect(cache.store.getState().entry).toEqual({ accountId: AYLA, phase: "ready", code: CODE });
  refresh.resolve({ accountId: AYLA, code: CODE });
  await refreshing;
  await cache.read(AYLA, true);
  expect(cache.store.getState().entry).toEqual({ accountId: AYLA, phase: "ready", code: CODE });
  expect(phases.filter((phase) => phase === "loading")).toHaveLength(1);
  expect(phases).not.toContain("failed");
});
