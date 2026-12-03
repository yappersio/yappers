import { beforeEach, describe, expect, it, vi } from "vitest";

import { myYappsList, myYappsSaveInstance } from "../../bridge/myYappsBridge";
import { catalogSourceOf } from "./catalogSources";
import { refreshSavedYapps, resetSavedYappsForTest, saveToMyYapps, saveYappState } from "./saveToMyYapps";

vi.mock("../../bridge/myYappsBridge", () => ({ myYappsList: vi.fn(), myYappsSaveInstance: vi.fn() }));
vi.mock("./catalogSources", () => ({ catalogSourceOf: vi.fn() }));

const HASH = "a".repeat(64);
const yapp = (id: string, kind: "catalog" | "file") => ({
  id, name: "Checklist", description: null, fileName: "checklist.xdc", size: 10, version: null,
  source: kind === "catalog" ? { kind, appId: "checklist" } : { kind }, addedAtMs: 1,
});

beforeEach(() => {
  resetSavedYappsForTest();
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
    await saveToMyYapps({ instance: "inst-1" });
    expect(myYappsSaveInstance).toHaveBeenLastCalledWith("inst-1", "checklist");
    vi.mocked(catalogSourceOf).mockReturnValueOnce(null);
    vi.mocked(myYappsSaveInstance).mockResolvedValue(yapp("b".repeat(64), "file"));
    await saveToMyYapps({ instance: "inst-2" });
    expect(myYappsSaveInstance).toHaveBeenLastCalledWith("inst-2", null);
  });
});
