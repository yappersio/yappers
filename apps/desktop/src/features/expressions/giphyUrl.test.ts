import { describe, expect, it } from "vitest";

import { GIPHY_MEDIA_HOSTS, giphyMediaUrl } from "./giphyUrl";

describe("GIPHY media URLs", () => {
  it("accepts the enumerated rendition shapes", () => {
    for (const value of [
      "https://media.giphy.com/media/abc/giphy.gif",
      "https://media3.giphy.com/media/v1.YWJj/giphy.webp",
      "https://i.giphy.com/abc.gif",
      "https://i.giphy.com/media/v1.YWJj/giphy.webp",
    ]) {
      expect(giphyMediaUrl(value, "animated")).not.toBeNull();
    }
    for (const value of [
      "https://media.giphy.com/media/abc/giphy_s.png",
      "https://media.giphy.com/media/abc/giphy_s.jpg",
      "https://media.giphy.com/media/abc/giphy_s.jpeg",
    ]) {
      expect(giphyMediaUrl(value, "still")).not.toBeNull();
      expect(giphyMediaUrl(value, "animated")).toBeNull();
    }
  });

  it("refuses every hostile form", () => {
    for (const value of [
      "http://media.giphy.com/media/abc/giphy.gif",
      "https://media.giphy.com.evil.test/media/abc/giphy.gif",
      "https://evil.test/?u=https://media.giphy.com/x.gif",
      "https://user@media.giphy.com/media/abc/giphy.gif",
      "https://media.giphy.com:443/media/abc/giphy.gif",
      "https://media.giphy.com:8443/media/abc/giphy.gif",
      "https://media.giphy.com@evil.test/media/abc/giphy.gif",
      "https://media.giphy.com/media/../../evil.gif",
      "https://media.giphy.com/media/abc/../evil.gif",
      "https://media.giphy.com/%2f%2fevil.test/x.gif",
      "https://media.giphy.com/media/abc/%2e%2e/x.gif",
      "https://media.giphy.com./media/abc/giphy.gif",
      "https://api.giphy.com/v1/gifs/x",
      "https://giphy.com/gifs/abc",
      "https://media.giphy.com/media/abc/giphy.mp4",
      "blob:https://media.giphy.com/x",
      "data:image/gif;base64,AAAA",
      "https://m\u00e9di\u00e1.giphy.com/media/abc/giphy.gif",
      "//media.giphy.com/media/abc/giphy.gif",
      "https://media.giphy.com/media/abc\\giphy.gif",
      "javascript:alert(1)",
      "",
    ]) {
      expect(giphyMediaUrl(value), value).toBeNull();
    }
  });

  it("strips a tracking query, as authoring does, and keeps the seven hosts exact", () => {
    expect(giphyMediaUrl("https://media.giphy.com/media/abc/giphy.gif?cid=1")).toBe(
      "https://media.giphy.com/media/abc/giphy.gif",
    );
    expect(GIPHY_MEDIA_HOSTS).toHaveLength(7);
  });

  // The live API (2026-11) answers four-segment paths with a per-request tracking segment.
  it("drops the API's v1 tracking segment to the classic rendition path", () => {
    const token = `v1.${"Y2lkPTc5MGI3NjEx".repeat(6)}`;
    expect(giphyMediaUrl(`https://media1.giphy.com/media/${token}/R7m04yMaGWVeE/200.gif?cid=x&ct=g`))
      .toBe("https://media1.giphy.com/media/R7m04yMaGWVeE/200.gif");
    expect(giphyMediaUrl(`https://media4.giphy.com/media/${token}/3o85g5Tyn7isD1OOre/200_s.gif`, "still"))
      .toBe("https://media4.giphy.com/media/3o85g5Tyn7isD1OOre/200_s.gif");
    for (const value of [
      `https://media1.giphy.com/media/${token}/../200.gif`,
      `https://media1.giphy.com/media/v2.abc/R7m04yMaGWVeE/200.gif`,
      `https://media1.giphy.com/media/${token}/R7m04yMaGWVeE/200.mp4`,
      `https://media1.giphy.com/other/${token}/R7m04yMaGWVeE/200.gif`,
    ]) {
      expect(giphyMediaUrl(value), value).toBeNull();
    }
    expect(GIPHY_MEDIA_HOSTS).toContain("i.giphy.com");
  });
});
