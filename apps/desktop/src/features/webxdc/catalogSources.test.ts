import { beforeEach, describe, expect, it, vi } from "vitest";

import { useSlot } from "../../test/scopedStorage";
import { parseCatalogSources } from "./catalogSources";

const source = { appId: "org.yappers.checklist", version: "1.0.0", sha256: "ab".repeat(32), keyFingerprint: "b3c9" };
const NONE = { sources: {}, bundles: {} };

describe("catalog sources", () => {
  it("reads this version's document, with and without the bundles it was verified for", () => {
    expect(parseCatalogSources(JSON.stringify({ version: 1, sources: { abc: source } })))
      .toEqual({ sources: { abc: source }, bundles: {} });
    expect(parseCatalogSources(JSON.stringify({ version: 1, sources: { abc: source }, bundles: { abc: "h" } })))
      .toEqual({ sources: { abc: source }, bundles: { abc: "h" } });
  });

  it("treats any other version or shape as nothing stored", () => {
    expect(parseCatalogSources(null)).toEqual(NONE);
    expect(parseCatalogSources("not json")).toEqual(NONE);
    expect(parseCatalogSources(JSON.stringify({ version: 2, sources: { abc: source } }))).toEqual(NONE);
    expect(parseCatalogSources(JSON.stringify({ version: 1, sources: { abc: { ...source, extra: 1 } } }))).toEqual(NONE);
  });
});

describe("a source speaks for its own bundle only", () => {
  const A = "a".repeat(64), B = "b".repeat(64);
  let storage: Storage;
  async function load() {
    vi.resetModules();
    return import("./catalogSources");
  }
  beforeEach(() => { storage = useSlot("0123456789abcdef"); });

  it("is gone once the room runs another bundle, and back with the verified one", async () => {
    const { catalogSourceOf, forgetCatalogSource, rememberCatalogSource } = await load();
    rememberCatalogSource("room", { ...source, bundleHash: A });
    expect(catalogSourceOf({ instance: "room", bundleHash: A })).toEqual(source);
    expect(catalogSourceOf({ instance: "room", bundleHash: B })).toBeNull();
    forgetCatalogSource("room");
    expect(catalogSourceOf({ instance: "room", bundleHash: A })).toBeNull();
  });

  it("opens the notes an older version wrote, as a file, and keeps them when it writes", async () => {
    const key = "a.0123456789abcdef.hub.webxdc.catalog-sources.v1";
    storage.setItem(key, JSON.stringify({ version: 1, sources: { old: source } }));
    const { catalogSourceOf, rememberCatalogSource } = await load();
    expect(catalogSourceOf({ instance: "old", bundleHash: A })).toBeNull();
    rememberCatalogSource("new", { ...source, bundleHash: B });
    expect(catalogSourceOf({ instance: "new", bundleHash: B })).toEqual(source);
    // The older version's own fields keep their shape, so it still reads the document.
    expect(JSON.parse(storage.getItem(key)!)).toEqual({ version: 1, sources: { old: source, new: source }, bundles: { new: B } });
  });
});
