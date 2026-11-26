import { describe, expect, it } from "vitest";

import { parseMyYappLinkPreview, parseMyYappsList } from "./myYappsBridge";

const ID = "a".repeat(64);

describe("My Yapps over the bridge", () => {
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
