import { invoke } from "@tauri-apps/api/core";
import { beforeEach, describe, expect, it, vi } from "vitest";

import { encodeBinaryEnvelope } from "./binaryBridge";
import { myYappsAddFile, myYappsBundle, parseMyYappLinkPreview, parseMyYappsList } from "./myYappsBridge";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));

const ID = "a".repeat(64);

beforeEach(() => {
  vi.mocked(invoke).mockReset();
});

describe("My Yapps over the bridge", () => {
  it("adds a Yapp file as a binary envelope, never a JSON number array", async () => {
    const yapp = { id: ID, name: "Board", description: null, fileName: "board.xdc", size: 3, version: null, source: { kind: "file" }, addedAtMs: 1 };
    vi.mocked(invoke).mockResolvedValue(yapp);
    const bytes = Uint8Array.of(0, 255, 3);
    await expect(myYappsAddFile("board.xdc", bytes)).resolves.toEqual(yapp);
    expect(invoke).toHaveBeenCalledWith(
      "my_yapps_add_file",
      encodeBinaryEnvelope({ request: { fileName: "board.xdc" } }, bytes),
    );
  });

  it("reads a held Yapp's bundle as raw ArrayBuffer bytes", async () => {
    const bytes = Uint8Array.of(80, 75, 5, 6).buffer;
    vi.mocked(invoke).mockResolvedValue(bytes);
    await expect(myYappsBundle(ID)).resolves.toEqual(new Uint8Array(bytes));
    expect(invoke).toHaveBeenCalledWith("my_yapps_bundle", { request: { id: ID } });
    vi.mocked(invoke).mockResolvedValue([80, 75, 5, 6]);
    await expect(myYappsBundle(ID)).rejects.toThrow();
    await expect(myYappsBundle("../x")).rejects.toThrow();
  });

  it("reads the official list and each kept Yapp with its source", () => {
    const list = parseMyYappsList({
      official: [{ id: ID, name: "Checklist", description: "A list.", fileName: "checklist.xdc", size: 9_664 }],
      yapps: [
        { id: "b".repeat(64), name: "Chess", description: null, fileName: "chess.xdc", size: 1, version: "1.0.0",
          source: { kind: "catalog", appId: "chess" }, addedAtMs: 5 },
        { id: "c".repeat(64), name: "Board", description: null, fileName: "board.xdc", size: 2, version: null,
          source: { kind: "link", src: "https://yappers.io/yapps/board.update.json" }, addedAtMs: 4 },
        { id: "d".repeat(64), name: "Mine", description: null, fileName: "mine.xdc", size: 3, version: null,
          source: { kind: "file" }, addedAtMs: 3 },
      ],
    });
    expect(list.official[0]!.name).toBe("Checklist");
    expect(list.yapps.map((yapp) => yapp.source.kind)).toEqual(["catalog", "link", "file"]);
  });

  it("refuses a malformed id, source or extra field", () => {
    const yapp = { id: ID, name: "x", description: null, fileName: "x.xdc", size: 1, version: null, source: { kind: "file" }, addedAtMs: 1 };
    expect(() => parseMyYappsList({ official: [], yapps: [{ ...yapp, id: "../x" }] })).toThrow();
    expect(() => parseMyYappsList({ official: [], yapps: [{ ...yapp, source: { kind: "web" } }] })).toThrow();
    expect(() => parseMyYappsList({ official: [], yapps: [{ ...yapp, path: "C:/x" }] })).toThrow();
    expect(() => parseMyYappLinkPreview({
      src: "https://yappers.io/yapps/x.xdc", id: ID, name: "x", description: null, author: null, version: null, size: 1, verified: "yes",
    })).toThrow();
  });
});
