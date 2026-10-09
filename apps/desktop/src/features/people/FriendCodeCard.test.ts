import { beforeEach, describe, expect, it, vi } from "vitest";

import { friendShortCode, rotateFriendShortCode } from "../../bridge/shortCodesBridge";
import { enCatalog } from "../../i18n/catalogs/en";
import { trCatalog } from "../../i18n/catalogs/tr";

import { changeFriendCodeRequest } from "./FriendCodeCard";
import {
  friendCodeStore,
  loadFriendCode,
  refreshFriendCode,
  rotateFriendCode,
} from "./friendCodeStore";

vi.mock("../../bridge/shortCodesBridge", () => ({
  friendShortCode: vi.fn(),
  rotateFriendShortCode: vi.fn(),
}));

const AYLA = "a".repeat(64);
const MERT = "b".repeat(64);

beforeEach(() => {
  vi.mocked(friendShortCode).mockReset();
  vi.mocked(rotateFriendShortCode).mockReset();
  friendCodeStore.setState({ entry: null });
});

describe("Your friend code", () => {
  it("reads the code once per account, however often People opens", async () => {
    vi.mocked(friendShortCode).mockResolvedValue({ code: "4XH2K-9MQ7R" });
    await loadFriendCode(AYLA);
    await loadFriendCode(AYLA);
    expect(friendShortCode).toHaveBeenCalledTimes(1);
    expect(friendCodeStore.getState().entry).toEqual({
      accountId: AYLA,
      phase: "ready",
      code: "4XH2K-9MQ7R",
    });
  });

  it("keeps a failure's code, and Try again reads again", async () => {
    vi.mocked(friendShortCode).mockRejectedValueOnce({ code: "code_unreachable" });
    await loadFriendCode(AYLA);
    expect(friendCodeStore.getState().entry).toEqual({
      accountId: AYLA,
      phase: "failed",
      errorCode: "code_unreachable",
    });
    vi.mocked(friendShortCode).mockResolvedValue({ code: "4XH2K-9MQ7R" });
    await loadFriendCode(AYLA, true);
    expect(friendCodeStore.getState().entry?.phase).toBe("ready");
  });

  it("never lands an answer for an account no longer on screen", async () => {
    let resolve: (value: { code: string }) => void = () => {};
    vi.mocked(friendShortCode).mockReturnValueOnce(new Promise((done) => (resolve = done)));
    const first = loadFriendCode(AYLA);
    vi.mocked(friendShortCode).mockResolvedValueOnce({ code: "7777M-MMMMM" });
    await loadFriendCode(MERT);
    resolve({ code: "4XH2K-9MQ7R" });
    await first;
    expect(friendCodeStore.getState().entry).toEqual({
      accountId: MERT,
      phase: "ready",
      code: "7777M-MMMMM",
    });
  });
});

describe("the day's code (R-FRIEND-1)", () => {
  it("reads a shown code again without a loader, and keeps it when the read fails", async () => {
    friendCodeStore.setState({ entry: { accountId: AYLA, phase: "ready", code: "4XH2K-9MQ7R" } });
    let resolve: (value: { code: string }) => void = () => {};
    vi.mocked(friendShortCode).mockReturnValueOnce(new Promise((done) => (resolve = done)));
    const refreshing = refreshFriendCode(AYLA);
    expect(friendCodeStore.getState().entry).toMatchObject({ phase: "ready", code: "4XH2K-9MQ7R" });
    resolve({ code: "9ZZZZ-00000" });
    await refreshing;
    expect(friendCodeStore.getState().entry).toMatchObject({ phase: "ready", code: "9ZZZZ-00000" });
    vi.mocked(friendShortCode).mockRejectedValueOnce({ code: "code_unreachable" });
    await refreshFriendCode(AYLA);
    expect(friendCodeStore.getState().entry).toMatchObject({ phase: "ready", code: "9ZZZZ-00000" });
  });

  it("reads nothing for a code that is not shown", async () => {
    await refreshFriendCode(AYLA);
    friendCodeStore.setState({ entry: { accountId: MERT, phase: "ready", code: "4XH2K-9MQ7R" } });
    await refreshFriendCode(AYLA);
    expect(friendShortCode).not.toHaveBeenCalled();
  });
});

describe("Change code", () => {
  it("asks first, saying the old code stops working", () => {
    const run = vi.fn(async () => null);
    const request = changeFriendCodeRequest(enCatalog.shortCodes, enCatalog.people.error, run);
    expect(request.title).toBe("Change your friend code?");
    expect(request.description).toContain("Your current code stops working");
    expect(request.confirmLabel).toBe("Change code");
    expect(run).not.toHaveBeenCalled();
    const turkish = changeFriendCodeRequest(trCatalog.shortCodes, trCatalog.people.error, run);
    expect(turkish.description).not.toBe(request.description);
  });

  it("replaces the shown code once confirmed", async () => {
    friendCodeStore.setState({ entry: { accountId: AYLA, phase: "ready", code: "4XH2K-9MQ7R" } });
    vi.mocked(rotateFriendShortCode).mockResolvedValue({ code: "9ZZZZ-00000" });
    const request = changeFriendCodeRequest(enCatalog.shortCodes, enCatalog.people.error, () =>
      rotateFriendCode(AYLA),
    );
    await expect(request.action?.(new AbortController().signal)).resolves.toEqual({ ok: true });
    expect(friendCodeStore.getState().entry).toEqual({
      accountId: AYLA,
      phase: "ready",
      code: "9ZZZZ-00000",
    });
  });

  it("keeps the old code and says why when the change is refused", async () => {
    friendCodeStore.setState({ entry: { accountId: AYLA, phase: "ready", code: "4XH2K-9MQ7R" } });
    vi.mocked(rotateFriendShortCode).mockRejectedValue({ code: "code_unreachable" });
    const request = changeFriendCodeRequest(enCatalog.shortCodes, enCatalog.people.error, () =>
      rotateFriendCode(AYLA),
    );
    await expect(request.action?.(new AbortController().signal)).resolves.toEqual({
      ok: false,
      message: "The code registry can't be reached right now. Try again.",
    });
    expect(friendCodeStore.getState().entry).toMatchObject({ code: "4XH2K-9MQ7R" });
  });
});
