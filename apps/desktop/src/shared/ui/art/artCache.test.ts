import { describe, expect, it } from "vitest";

import { AVATAR_CACHE_LIMIT, avatarKey, createUrlCache, integerScale, otherExperience, pictureKey } from "./artCache";
import { sizeSvgRoot } from "./artRaster";

describe("art caches (design-system 11.7, 11.11)", () => {
  it("creates once per key and returns the cached URL after", () => {
    let created = 0;
    const cache = createUrlCache(4, () => undefined);
    const make = () => `blob:${(created += 1)}`;
    expect(cache.get("a", make)).toBe("blob:1");
    expect(cache.get("a", make)).toBe("blob:1");
    expect(created).toBe(1);
  });

  it("evicts the least recently used entry and revokes its URL", () => {
    const revoked: string[] = [];
    const cache = createUrlCache(2, (url) => revoked.push(url));
    cache.get("a", () => "blob:a");
    cache.get("b", () => "blob:b");
    cache.get("a", () => "unused");
    cache.get("c", () => "blob:c");
    expect(revoked).toEqual(["blob:b"]);
    expect(cache.peek("a")).toBe("blob:a");
    expect(cache.size()).toBe(2);
  });

  it("keys avatars by look, seed and initials, Pixel City's by integer scale too", () => {
    expect(avatarKey("sky-light", "acct", "AL", 1.25)).toBe("sky-light|acct|AL");
    expect(avatarKey("sky-light", "acct", "AL", 2)).toBe("sky-light|acct|AL");
    expect(avatarKey("sky-light", "acct", "GH", 1)).not.toBe(avatarKey("sky-light", "acct", "AL", 1));
    expect(avatarKey("pixel-dark", "acct", "AL", 1.25)).toBe("pixel-dark|acct|AL|x1");
    expect(avatarKey("pixel-dark", "acct", "AL", 1.5)).toBe("pixel-dark|acct|AL|x2");
    expect(integerScale(0.5)).toBe(1);
    expect(AVATAR_CACHE_LIMIT).toBe(2_048);
  });

  it("revokes another experience's art on an experience change", () => {
    const revoked: string[] = [];
    const cache = createUrlCache(10, (url) => revoked.push(url));
    cache.get(avatarKey("sky-light", "a", "A", 1), () => "blob:sky-light");
    cache.get(avatarKey("sky-dark", "a", "A", 1), () => "blob:sky-dark");
    cache.get(pictureKey("night-dark", "thumb", "gen:a:0", 256), () => "blob:night");
    cache.drop(otherExperience("sky-dark"));
    expect(revoked).toEqual(["blob:night"]);
    expect(cache.size()).toBe(2);
  });
});

describe("the raster pipeline (design-system 11.11)", () => {
  const body = '<rect width="1920" height="1080"/>';

  it("sizes a viewBox-only root to the target box, keeping its aspect rule", () => {
    const svg = `<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 1920 1080" preserveAspectRatio="xMidYMid slice">${body}</svg>`;
    expect(sizeSvgRoot(svg, 2160, 1350)).toBe(
      `<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 1920 1080" preserveAspectRatio="xMidYMid slice" width="2160" height="1350">${body}</svg>`,
    );
  });

  it("replaces an existing root size and adds a viewBox when there is none", () => {
    const svg = `<?xml version="1.0"?><svg width='1920' height="1080" xmlns="http://www.w3.org/2000/svg">${body}<rect width="4" height="4"/></svg>`;
    expect(sizeSvgRoot(svg, 960, 540)).toBe(
      `<?xml version="1.0"?><svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 1920 1080" width="960" height="540">${body}<rect width="4" height="4"/></svg>`,
    );
  });

  it("rejects a document without an SVG root", () => {
    expect(() => sizeSvgRoot("<div></div>", 10, 10)).toThrow();
  });
});
