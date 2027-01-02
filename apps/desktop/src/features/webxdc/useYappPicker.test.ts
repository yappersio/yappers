import { beforeEach, describe, expect, it, vi } from "vitest";

import {
  MAX_BUNDLE_BYTES,
  myYappsAddCatalog,
  myYappsAddFile,
  myYappsBundle,
} from "../../bridge/myYappsBridge";
import type { WebxdcCatalog } from "../../bridge/webxdcBridge";

import { catalogYappPick, fileYappPick, keptYappPick } from "./useYappPicker";

vi.mock("../../bridge/myYappsBridge", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../../bridge/myYappsBridge")>()),
  myYappsList: vi.fn(),
  myYappsBundle: vi.fn(),
  myYappsAddCatalog: vi.fn(),
  myYappsAddFile: vi.fn(),
  myYappsUpdate: vi.fn(),
  myYappsRemove: vi.fn(),
}));

const CATALOG: WebxdcCatalog = {
  apps: [],
  catalogSha256: "a".repeat(64),
  keyFingerprint: "b".repeat(64),
};
const APP = {
  id: "org.yappers.checklist",
  name: { en: "Checklist" },
  description: { en: "A shared list" },
  version: "1.0.0",
  sha256: "c".repeat(64),
  size: 4,
  licence: "MIT",
  source: "https://github.com/yappers/yappers-apps",
  minApi: 1,
  supported: true,
};
const YAPP = {
  id: "d".repeat(64),
  name: "Checklist",
  description: null,
  fileName: "checklist.xdc",
  size: 4,
  version: "1.0.0",
  source: { kind: "catalog" as const, appId: APP.id },
  addedAtMs: 1,
};

beforeEach(() => {
  vi.mocked(myYappsBundle).mockReset();
  vi.mocked(myYappsAddCatalog).mockReset();
  vi.mocked(myYappsAddFile).mockReset();
});

describe("Yapp picker bundle sources", () => {
  it("reads an official or kept Yapp's bundle", async () => {
    vi.mocked(myYappsBundle).mockResolvedValue(Uint8Array.of(1, 2));
    await expect(keptYappPick("official:x", "x", "Checklist", "checklist.xdc")).resolves.toEqual({
      key: "official:x",
      name: "Checklist",
      fileName: "checklist.xdc",
      bytes: Uint8Array.of(1, 2),
      catalog: null,
    });
  });

  it("downloads a catalog app into My Yapps and keeps its signed source", async () => {
    vi.mocked(myYappsAddCatalog).mockResolvedValue(YAPP);
    vi.mocked(myYappsBundle).mockResolvedValue(Uint8Array.of(1, 2));

    const picked = await catalogYappPick(APP, CATALOG, "Checklist");

    expect(myYappsAddCatalog).toHaveBeenCalledWith(APP.id);
    expect(picked).toEqual({
      key: `catalog:${APP.id}`,
      name: "Checklist",
      fileName: "checklist.xdc",
      bytes: Uint8Array.of(1, 2),
      catalog: {
        appId: APP.id,
        version: "1.0.0",
        sha256: APP.sha256,
        keyFingerprint: CATALOG.keyFingerprint,
        bundleHash: YAPP.id,
      },
    });
  });

  it("names no source when the host added another version than the entry shown", async () => {
    vi.mocked(myYappsAddCatalog).mockResolvedValue({ ...YAPP, version: "1.2.0" });
    vi.mocked(myYappsBundle).mockResolvedValue(Uint8Array.of(1, 2));
    expect((await catalogYappPick(APP, CATALOG, "Checklist")).catalog).toBeNull();
  });

  it("reads a .xdc file from this device and keeps it in My Yapps", async () => {
    vi.mocked(myYappsAddFile).mockResolvedValue({
      ...YAPP,
      name: "Board",
      fileName: "board.xdc",
      version: null,
      source: { kind: "file" },
    });
    const bytes = Uint8Array.of(80, 75, 5, 6);
    const file = {
      name: "board.xdc",
      size: bytes.byteLength,
      arrayBuffer: async () => bytes.buffer,
    } as File;

    await expect(fileYappPick(file)).resolves.toEqual({
      key: "file:board.xdc:4",
      name: "board",
      fileName: "board.xdc",
      bytes,
      catalog: null,
    });
    expect(myYappsAddFile).toHaveBeenCalledWith("board.xdc", bytes);
  });

  it("refuses an oversized or empty .xdc before reading its bytes", async () => {
    const read = vi.fn(async () => new ArrayBuffer(4));
    for (const size of [0, MAX_BUNDLE_BYTES + 1]) {
      const file = { name: "huge.xdc", size, arrayBuffer: read } as unknown as File;
      await expect(fileYappPick(file)).rejects.toEqual({ code: "webxdc_invalid_bundle" });
    }
    expect(read).not.toHaveBeenCalled();
    expect(myYappsAddFile).not.toHaveBeenCalled();
  });
});
