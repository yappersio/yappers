import { describe, expect, it, vi } from "vitest";

import type { ScopedJoinPreview } from "../../bridge/linkPreviewBridge";

import { createInvitePreviewCache } from "./invitePreviewCache";

const LINK = `yapinvite1:${"A".repeat(24)}`;

const answer = (status: ScopedJoinPreview["status"]): ScopedJoinPreview => ({
  status,
  spaceId: "s".repeat(64),
  linkKind: "invite",
  linkText: LINK,
  hintedName: null,
  details: null,
});

function setup(status: ScopedJoinPreview["status"] = "expired") {
  let now = 1_000;
  const preview = vi.fn(async (_link: string) => answer(status));
  const cache = createInvitePreviewCache({ preview, now: () => now });
  return { cache, preview, tick: (ms: number) => void (now += ms) };
}

describe("the invitation preview cache", () => {
  it("a late older request cannot overwrite a newer fresh answer", async () => {
    const resolves: Array<(value: ScopedJoinPreview) => void> = [];
    const cache = createInvitePreviewCache({ now: () => 1_000,
      preview: () => new Promise((resolve) => resolves.push(resolve)) });
    const old = cache.load(LINK), fresh = cache.load(LINK, true);
    resolves[1]!(answer("alreadyMember")); await fresh;
    resolves[0]!(answer("open")); await old;
    expect(cache.peek(LINK)?.status).toBe("alreadyMember");
  });

  it("a stale finally cannot remove the newer in-flight request", async () => {
    const resolves: Array<(value: ScopedJoinPreview) => void> = [];
    const preview = vi.fn(() => new Promise<ScopedJoinPreview>((resolve) => resolves.push(resolve)));
    const cache = createInvitePreviewCache({ now: () => 1_000, preview });
    const old = cache.load(LINK), fresh = cache.load(LINK, true);
    resolves[0]!(answer("open")); await old;
    expect(cache.peek(LINK)).toBeNull();
    expect(cache.load(LINK)).toBe(fresh);
    resolves[1]!(answer("revoked")); await fresh;
    expect(preview).toHaveBeenCalledTimes(2);
    expect(cache.peek(LINK)?.status).toBe("revoked");
  });
  it("answers again from memory for a few seconds", async () => {
    const { cache, preview, tick } = setup();
    const first = await cache.load(LINK);
    tick(19_000);
    expect(await cache.load(LINK)).toBe(first);
    expect(cache.peek(LINK)).toBe(first);
    expect(preview).toHaveBeenCalledTimes(1);
    tick(2_000);
    expect(cache.peek(LINK)).toBeNull();
    await cache.load(LINK);
    expect(preview).toHaveBeenCalledTimes(2);
  });

  it("keeps a 'nobody answered' for less time than an answer", async () => {
    const { cache, preview, tick } = setup("unreachable");
    await cache.load(LINK);
    tick(3_000);
    expect(cache.peek(LINK)).not.toBeNull();
    tick(2_000);
    expect(cache.peek(LINK)).toBeNull();
    await cache.load(LINK);
    expect(preview).toHaveBeenCalledTimes(2);
  });

  it("shares one lookup between cards that ask for the same link at once", async () => {
    const { cache, preview } = setup();
    const [one, two] = await Promise.all([cache.load(LINK), cache.load(LINK)]);
    expect(one).toBe(two);
    expect(preview).toHaveBeenCalledTimes(1);
  });

  it("looks afresh when asked to, and keeps the fresh answer", async () => {
    const { cache, preview } = setup("open");
    await cache.load(LINK);
    preview.mockResolvedValueOnce(answer("alreadyMember"));
    const fresh = await cache.load(LINK, true);
    expect(fresh.status).toBe("alreadyMember");
    expect(cache.peek(LINK)?.status).toBe("alreadyMember");
    expect(preview).toHaveBeenCalledTimes(2);
  });

  it("tells the backend when the reader asked for a private link's preview", async () => {
    const { cache, preview } = setup("needsClick");
    await cache.load(LINK);
    await cache.load(LINK, true, true);
    expect(preview).toHaveBeenLastCalledWith(LINK, true, null);
    await cache.load(LINK, true, false, "f".repeat(64));
    expect(preview).toHaveBeenLastCalledWith(LINK, false, "f".repeat(64));
  });

  it("does not keep a lookup that failed, and throws it", async () => {
    const { cache, preview } = setup();
    preview.mockRejectedValueOnce({ code: "account_not_ready" });
    await expect(cache.load(LINK)).rejects.toEqual({ code: "account_not_ready" });
    expect(cache.peek(LINK)).toBeNull();
    await expect(cache.load(LINK)).resolves.toBeDefined();
  });

  it("keeps a bounded number of links, the least recently used going first", async () => {
    const { cache, preview } = setup();
    for (let index = 0; index < 64; index += 1) await cache.load(`yapinvite1:link${index}`);
    await cache.load("yapinvite1:link0");
    await cache.load("yapinvite1:extra");
    expect(cache.peek("yapinvite1:link0")).not.toBeNull();
    expect(cache.peek("yapinvite1:link1")).toBeNull();
    expect(preview).toHaveBeenCalledTimes(65);
  });
});
