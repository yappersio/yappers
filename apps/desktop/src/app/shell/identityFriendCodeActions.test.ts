import { describe, expect, it, vi } from "vitest";

import { copyIdentityFriendCode, type IdentityCodeSnapshot } from "./identityFriendCodeActions";

const ACCOUNT = "a".repeat(64);
const CODE = "4XH2K-9MQ7R";
const ready = (): IdentityCodeSnapshot => ({ accountId: ACCOUNT, code: CODE, sharing: false });

describe("identity friend-code copying", () => {
  it("starts the ready-text clipboard write synchronously in the press", async () => {
    const write = vi.fn(async () => true);
    const result = copyIdentityFriendCode(ACCOUNT, CODE, ready, write);
    expect(write).toHaveBeenCalledExactlyOnceWith(CODE);
    await expect(result).resolves.toBe("copied");
  });

  it("does not touch the clipboard when sharing starts before a stale copy press", async () => {
    const write = vi.fn(async () => true);
    await expect(copyIdentityFriendCode(ACCOUNT, CODE, () => ({ ...ready(), sharing: true }), write))
      .resolves.toBe("stale");
    expect(write).not.toHaveBeenCalled();
  });

  it("rejects a stale account or rotated code before touching the clipboard", async () => {
    const write = vi.fn(async () => true);
    for (const state of [{ ...ready(), accountId: "b".repeat(64) }, { ...ready(), code: "9ZZZZ-00000" }]) {
      await expect(copyIdentityFriendCode(ACCOUNT, CODE, () => state, write)).resolves.toBe("stale");
    }
    expect(write).not.toHaveBeenCalled();
  });

  it("suppresses success feedback when sharing or the account changes during the clipboard promise", async () => {
    for (const change of [(state: IdentityCodeSnapshot) => { state.sharing = true; },
      (state: IdentityCodeSnapshot) => { state.accountId = "b".repeat(64); }]) {
      const state = ready();
      let finish!: (copied: boolean) => void;
      const result = copyIdentityFriendCode(ACCOUNT, CODE, () => state,
        () => new Promise((resolve) => { finish = resolve; }));
      change(state);
      finish(true);
      await expect(result).resolves.toBe("stale");
    }
  });

  it("reports a clipboard failure without returning the code in feedback", async () => {
    const result = await copyIdentityFriendCode(ACCOUNT, CODE, ready, async () => { throw new Error("denied"); });
    expect(result).toBe("failed");
    expect(result).not.toContain(CODE);
  });
});
