import { describe, expect, it } from "vitest";

import { parseCatalogSources } from "./catalogSources";

const source = { appId: "org.yappers.checklist", version: "1.0.0", sha256: "ab".repeat(32), keyFingerprint: "b3c9" };

describe("catalog sources", () => {
  it("reads this version's document", () => {
    expect(parseCatalogSources(JSON.stringify({ version: 1, sources: { abc: source } }))).toEqual({ abc: source });
  });

  it("treats any other version or shape as nothing stored", () => {
    expect(parseCatalogSources(null)).toEqual({});
    expect(parseCatalogSources("not json")).toEqual({});
    expect(parseCatalogSources(JSON.stringify({ version: 2, sources: { abc: source } }))).toEqual({});
    expect(parseCatalogSources(JSON.stringify({ version: 1, sources: { abc: { ...source, extra: 1 } } }))).toEqual({});
  });
});
