import { beforeEach, describe, expect, it, vi } from "vitest";

import { myYappsList, myYappsSaveInstance } from "../../bridge/myYappsBridge";
import { canonicalStore } from "../../state/canonical/canonicalStore";
import { catalogSourceOf } from "./catalogSources";
import {
  refreshSavedYapps, resetSavedYappsForTest, saveToMyYapps, savedYappIdsSnapshot, saveYappState,
} from "./saveToMyYapps";

vi.mock("../../bridge/myYappsBridge", () => ({ myYappsList: vi.fn(), myYappsSaveInstance: vi.fn() }));
vi.mock("./catalogSources", () => ({ catalogSourceOf: vi.fn() }));

const HASH = "a".repeat(64);
const yapp = (id: string, kind: "catalog" | "file") => ({
  id, name: "Checklist", description: null, fileName: "checklist.xdc", size: 10, version: null,
  source: kind === "catalog" ? { kind, appId: "checklist" } : { kind }, addedAtMs: 1,
});

/** Puts account `accountId` on screen. */
function showAccount(accountId: string): void {
  canonicalStore.setState({
    loadState: { kind: "ready", snapshot: { account: { state: "ready", accountId } } } as never,
  });
}

function deferred<T>(): { promise: Promise<T>; resolve(value: T): void } {
  let resolve!: (value: T) => void;
  const promise = new Promise<T>((settle) => {
    resolve = settle;
  });
  return { promise, resolve };
}

const listOf = (...ids: string[]) => ({ official: [], yapps: ids.map((id) => yapp(id, "file")) });

beforeEach(() => {
  resetSavedYappsForTest();
  showAccount("account-a");
  vi.mocked(myYappsList).mockReset();
  vi.mocked(myYappsSaveInstance).mockReset();
  vi.mocked(catalogSourceOf).mockReset();
});

describe("Save to My Yapps", () => {
  it("offers the action, shows In My Yapps once saved, and waits while the list is unread", async () => {
    expect(saveYappState(null, HASH)).toBe("unknown");
    expect(saveYappState(new Set(), HASH)).toBe("save");
    expect(saveYappState(new Set([HASH]), HASH)).toBe("saved");
    vi.mocked(myYappsList).mockResolvedValue({ official: [], yapps: [yapp(HASH, "file")] });
    await refreshSavedYapps();
    expect(myYappsList).toHaveBeenCalledTimes(1);
  });

  it("passes the catalog entry this device noted, and none for a sent file", async () => {
    vi.mocked(catalogSourceOf).mockReturnValueOnce({ appId: "checklist", version: "1.2.0", sha256: "f".repeat(64), keyFingerprint: "k" });
    vi.mocked(myYappsSaveInstance).mockResolvedValue(yapp(HASH, "catalog"));
    await saveToMyYapps({ instance: "inst-1", bundleHash: "b".repeat(64) });
    expect(myYappsSaveInstance).toHaveBeenLastCalledWith("inst-1", "checklist");
    vi.mocked(catalogSourceOf).mockReturnValueOnce(null);
    vi.mocked(myYappsSaveInstance).mockResolvedValue(yapp("b".repeat(64), "file"));
    await saveToMyYapps({ instance: "inst-2", bundleHash: "b".repeat(64) });
    expect(myYappsSaveInstance).toHaveBeenLastCalledWith("inst-2", null);
  });

  it("fetches a bundle this device does not hold yet, then saves once more", async () => {
    vi.mocked(catalogSourceOf).mockReturnValue(null);
    vi.mocked(myYappsSaveInstance)
      .mockRejectedValueOnce({ code: "webxdc_bundle_unavailable" })
      .mockResolvedValueOnce(yapp(HASH, "file"));
    const fetchBundle = vi.fn(async () => undefined);
    await expect(saveToMyYapps({ instance: "inst-3", bundleHash: "b".repeat(64) }, fetchBundle)).resolves.toMatchObject({ id: HASH });
    expect(fetchBundle).toHaveBeenCalledTimes(1);
    expect(myYappsSaveInstance).toHaveBeenCalledTimes(2);
  });

  it("fetches nothing for any other refusal, and a failed fetch is the save's answer", async () => {
    vi.mocked(catalogSourceOf).mockReturnValue(null);
    const fetchBundle = vi.fn(async () => undefined);
    vi.mocked(myYappsSaveInstance).mockRejectedValueOnce({ code: "chat_locked" });
    await expect(saveToMyYapps({ instance: "inst-4", bundleHash: "b".repeat(64) }, fetchBundle)).rejects.toMatchObject({ code: "chat_locked" });
    expect(fetchBundle).not.toHaveBeenCalled();
    vi.mocked(myYappsSaveInstance).mockRejectedValueOnce({ code: "webxdc_bundle_unavailable" });
    const failing = vi.fn(async () => { throw { code: "attachment_unreachable" }; });
    await expect(saveToMyYapps({ instance: "inst-4", bundleHash: "b".repeat(64) }, failing)).rejects.toMatchObject({ code: "attachment_unreachable" });
  });

  it("keeps each account's ids apart and reads them again after a switch", async () => {
    vi.mocked(myYappsList).mockResolvedValueOnce(listOf(HASH));
    await refreshSavedYapps();
    expect(savedYappIdsSnapshot()).toEqual(new Set([HASH]));

    showAccount("account-b");
    expect(savedYappIdsSnapshot()).toBeNull();
    vi.mocked(myYappsList).mockResolvedValueOnce(listOf("b".repeat(64)));
    await refreshSavedYapps();
    expect(savedYappIdsSnapshot()).toEqual(new Set(["b".repeat(64)]));
  });

  it("drops a read that settles after the account switched", async () => {
    const slow = deferred<ReturnType<typeof listOf>>();
    vi.mocked(myYappsList).mockReturnValueOnce(slow.promise as never);
    const read = refreshSavedYapps();
    showAccount("account-b");
    slow.resolve(listOf(HASH));
    await read;
    expect(savedYappIdsSnapshot()).toBeNull();
  });

  it("starts a fresh read instead of reusing one in flight, and the newest wins", async () => {
    const first = deferred<ReturnType<typeof listOf>>();
    const second = deferred<ReturnType<typeof listOf>>();
    vi.mocked(myYappsList)
      .mockReturnValueOnce(first.promise as never)
      .mockReturnValueOnce(second.promise as never);
    const older = refreshSavedYapps();
    const newer = refreshSavedYapps();
    expect(myYappsList).toHaveBeenCalledTimes(2);
    second.resolve(listOf(HASH, "b".repeat(64)));
    await newer;
    first.resolve(listOf(HASH));
    await older;
    expect(savedYappIdsSnapshot()).toEqual(new Set([HASH, "b".repeat(64)]));
  });
});
