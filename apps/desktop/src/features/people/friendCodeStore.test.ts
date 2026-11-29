import { beforeEach, expect, it, vi } from "vitest";
import { friendShortCode, permanentFriendCode, rotateFriendShortCode } from "../../bridge/shortCodesBridge";
import { appLockStore } from "../lock/appLockStore";
import {
  adoptFriendCode, friendCodeStore, loadFriendCode, loadPermanentFriendCode, refreshFriendCode, rotateFriendCode,
} from "./friendCodeStore";

vi.mock("../../bridge/shortCodesBridge", () => ({
  friendShortCode: vi.fn(), rotateFriendShortCode: vi.fn(),
  permanentFriendCode: vi.fn(), rotatePermanentFriendCode: vi.fn(),
}));

function deferred() {
  let resolve!: (value: { code: string }) => void;
  const promise = new Promise<{ code: string }>((done) => { resolve = done; });
  return { promise, resolve };
}

beforeEach(() => {
  vi.resetAllMocks();
  friendCodeStore.setState({ entry: { accountId: "a", phase: "ready", code: "old" } });
});

it("rejects a refresh completed after rotation", async () => {
  const old = deferred();
  vi.mocked(friendShortCode).mockReturnValueOnce(old.promise);
  const refresh = refreshFriendCode("a");
  vi.mocked(rotateFriendShortCode).mockResolvedValue({ code: "rotated" });
  await rotateFriendCode("a");
  old.resolve({ code: "old" });
  await refresh;
  expect(friendCodeStore.getState().entry).toMatchObject({ code: "rotated" });
});

it("publishes only the newest overlapping refresh", async () => {
  const old = deferred(), fresh = deferred();
  vi.mocked(friendShortCode).mockReturnValueOnce(old.promise).mockReturnValueOnce(fresh.promise);
  const first = refreshFriendCode("a"), second = refreshFriendCode("a");
  fresh.resolve({ code: "fresh" });
  await second;
  old.resolve({ code: "old" });
  await first;
  expect(friendCodeStore.getState().entry).toMatchObject({ code: "fresh" });
});

it("rejects completions from an earlier A to B to A activation", async () => {
  const old = deferred();
  vi.mocked(friendShortCode).mockReturnValueOnce(old.promise)
    .mockResolvedValueOnce({ code: "b" }).mockResolvedValueOnce({ code: "new-a" });
  const first = refreshFriendCode("a");
  await loadFriendCode("b");
  await loadFriendCode("a");
  old.resolve({ code: "old" });
  await first;
  expect(friendCodeStore.getState().entry).toMatchObject({ accountId: "a", code: "new-a" });
});

it("hides a code whose validity could not be refreshed", async () => {
  vi.mocked(friendShortCode).mockRejectedValue({ code: "unavailable" });
  await refreshFriendCode("a");
  expect(friendCodeStore.getState().entry).toMatchObject({ phase: "failed", errorCode: "unavailable" });
});

it("does not let a refresh started during rotation replace the rotated code", async () => {
  const rotation = deferred();
  vi.mocked(rotateFriendShortCode).mockReturnValueOnce(rotation.promise);
  vi.mocked(friendShortCode).mockResolvedValue({ code: "old" });
  const changing = rotateFriendCode("a");
  await refreshFriendCode("a");
  rotation.resolve({ code: "rotated" });
  await changing;
  expect(friendCodeStore.getState().entry).toMatchObject({ code: "rotated" });
});

it("invalidates a refresh when the current-code owner adopts a new code", async () => {
  const old = deferred();
  vi.mocked(friendShortCode).mockReturnValueOnce(old.promise);
  const refreshing = refreshFriendCode("a");
  adoptFriendCode("a", "adopted");
  old.resolve({ code: "old" });
  await refreshing;
  expect(friendCodeStore.getState().entry).toMatchObject({ code: "adopted" });
});

it("asks for no friend code while the app is locked and keeps the code shown", async () => {
  appLockStore.setState({
    status: { passwordSet: true, locked: true, keysSealed: false, retryAtMs: null, seq: 1 },
  });
  try {
    await refreshFriendCode("a");
    await loadFriendCode("a");
    await loadFriendCode("b");
    await loadPermanentFriendCode("a");
    expect(friendShortCode).not.toHaveBeenCalled();
    expect(permanentFriendCode).not.toHaveBeenCalled();
    expect(friendCodeStore.getState().entry).toMatchObject({ accountId: "a", phase: "ready", code: "old" });
  } finally {
    appLockStore.setState({ status: null });
  }
});
