import { invoke } from "@tauri-apps/api/core";
import { beforeEach, describe, expect, it, vi } from "vitest";

import { fetchLinkImage, fetchLinkMedia, fetchLinkMetadata, LINK_MEDIA_MAX_BYTES,
  LINK_MEDIA_TYPES, scopedPreviewJoin } from "./linkPreviewBridge";

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(),
}));

const SPACE_ID = "ab".repeat(32);
const DETAILS = {
  spaceName: "Book club",
  memberCount: 12,
  onlineCount: 3,
  inviterName: "Ada",
  admission: "invite",
  expiresAtMs: 1_800_000_000_000,
  historyPolicy: "all",
};
const OPEN = {
  status: "open",
  spaceId: SPACE_ID,
  linkKind: "invite",
  linkText: "yapinvite1:AAAA",
  hintedName: "Book club",
  details: DETAILS,
};
const NO_LINK = {
  status: "invalid",
  spaceId: null,
  linkKind: null,
  linkText: null,
  hintedName: null,
  details: null,
};

beforeEach(() => {
  vi.mocked(invoke).mockReset();
});

describe("bounded link player IPC", () => {
  it("accepts plain provider metadata and passes only the requested URL", async () => {
    const details = { title: "A video", thumbnailUrl: "https://cdn.example.com/poster.jpg" };
    vi.mocked(invoke).mockResolvedValue(details);
    await expect(fetchLinkMetadata("https://vimeo.com/12345")).resolves.toEqual(details);
    expect(invoke).toHaveBeenCalledWith("fetch_link_metadata", { url: "https://vimeo.com/12345" });
  });

  it("rejects remote HTML, unbounded titles and unsafe thumbnail addresses", async () => {
    for (const response of [{ title: "A video", thumbnailUrl: null, html: "<iframe/>" },
      { title: "x".repeat(513), thumbnailUrl: null },
      { title: null, thumbnailUrl: "javascript:alert(1)" },
      { title: null, thumbnailUrl: "https://user@cdn.example.com/poster.png" }]) {
      vi.mocked(invoke).mockResolvedValue(response);
      await expect(fetchLinkMetadata("https://vimeo.com/12345")).rejects.toThrow("invalid");
    }
  });

  it("splits every supported media envelope without a JSON byte array", async () => {
    for (const contentType of LINK_MEDIA_TYPES) {
      vi.mocked(invoke).mockResolvedValue(imageResponse(contentType, [1, 2, 3]));
      const media = await fetchLinkMedia("https://media.example.com/song.mp3");
      expect(media.contentType).toBe(contentType);
      expect(Array.from(new Uint8Array(media.bytes))).toEqual([1, 2, 3]);
    }
    expect(invoke).toHaveBeenCalledWith("fetch_link_media", { url: "https://media.example.com/song.mp3" });
  });

  it("rejects oversized, empty, mistyped and non-binary media answers", async () => {
    for (const response of [new ArrayBuffer(LINK_MEDIA_MAX_BYTES + 32),
      imageResponse("video/mp4", []), imageResponse("text/html", [1, 2]),
      new Uint8Array([100, 1]).buffer, [1, 2, 3]]) {
      vi.mocked(invoke).mockResolvedValue(response);
      await expect(fetchLinkMedia("https://media.example.com/clip.mp4")).rejects.toThrow("invalid");
    }
  });
});

describe("the Space join preview", () => {
  it("passes the input as typed and reads an open preview", async () => {
    vi.mocked(invoke).mockResolvedValue(OPEN);
    await expect(scopedPreviewJoin("7k2p 9qxm")).resolves.toEqual(OPEN);
    expect(invoke).toHaveBeenCalledWith("scoped_preview_join", {
      linkOrCode: "7k2p 9qxm",
      userAsked: false,
    });
  });

  it("asks the backend to dial only when the user asked (M-06)", async () => {
    vi.mocked(invoke).mockResolvedValue({ ...OPEN, status: "needsClick", details: null });
    await expect(scopedPreviewJoin("yapinvite1:AAAA")).resolves.toMatchObject({
      status: "needsClick",
    });
    vi.mocked(invoke).mockResolvedValue(OPEN);
    await expect(scopedPreviewJoin("yapinvite1:AAAA", true)).resolves.toEqual(OPEN);
    expect(invoke).toHaveBeenLastCalledWith("scoped_preview_join", {
      linkOrCode: "yapinvite1:AAAA",
      userAsked: true,
    });
  });

  it("reads every verdict, with details only where they belong", async () => {
    const member = { ...OPEN, status: "alreadyMember" };
    const memberOffline = { ...OPEN, status: "alreadyMember", details: null };
    const closed = ["expired", "revoked", "notForYou", "unreachable", "needsUpdate", "needsClick"].map((status) => ({
      ...OPEN,
      status,
      details: null,
    }));
    for (const preview of [member, memberOffline, ...closed, NO_LINK]) {
      vi.mocked(invoke).mockResolvedValue(preview);
      await expect(scopedPreviewJoin("yapinvite1:AAAA")).resolves.toEqual(preview);
    }
    const unreachableCode = { ...NO_LINK, status: "unreachable" };
    vi.mocked(invoke).mockResolvedValue(unreachableCode);
    await expect(scopedPreviewJoin("7K2P9-QXMAB")).resolves.toEqual(unreachableCode);
  });

  it("reads all, fromGrant and an unstated history policy", async () => {
    for (const historyPolicy of ["all", "fromGrant", null] as const) {
      const preview = { ...OPEN, details: { ...DETAILS, historyPolicy } };
      vi.mocked(invoke).mockResolvedValue(preview);
      await expect(scopedPreviewJoin("yapinvite1:AAAA")).resolves.toMatchObject({
        details: { historyPolicy },
      });
    }
  });

  it("accepts an unnamed group's empty name", async () => {
    vi.mocked(invoke).mockResolvedValue({ ...OPEN, details: { ...DETAILS, spaceName: "" } });
    await expect(scopedPreviewJoin("yapinvite1:AAAA")).resolves.toMatchObject({ details: { spaceName: "" } });
  });

  it("rejects a preview whose parts disagree", async () => {
    for (const preview of [
      { ...OPEN, details: null },
      { ...OPEN, status: "revoked" },
      { ...OPEN, linkKind: null },
      { ...NO_LINK, hintedName: "Book club" },
      { ...OPEN, status: "joined" },
      { ...OPEN, spaceId: "not an id" },
      { ...OPEN, details: { ...DETAILS, onlineCount: 13 } },
      { ...OPEN, details: { ...DETAILS, admission: "maybe" } },
      { ...OPEN, details: { ...DETAILS, historyPolicy: "from_grant" } },
      { ...OPEN, details: { ...DETAILS, spaceName: 7 } },
      { ...OPEN, extra: 1 },
    ]) {
      vi.mocked(invoke).mockResolvedValue(preview);
      await expect(scopedPreviewJoin("yapinvite1:AAAA")).rejects.toThrow("invalid");
    }
  });
});

function imageResponse(contentType: string, image: number[]): ArrayBuffer {
  const bytes = [contentType.length, ...Array.from(contentType, (char) => char.charCodeAt(0))];
  return new Uint8Array([...bytes, ...image]).buffer;
}

describe("the link image fetch", () => {
  it("splits the content type from the image bytes", async () => {
    const png = [0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a];
    vi.mocked(invoke).mockResolvedValue(imageResponse("image/png", png));
    const image = await fetchLinkImage("https://example.com/cat.png");
    expect(invoke).toHaveBeenCalledWith("fetch_link_image", {
      url: "https://example.com/cat.png",
    });
    expect(image.contentType).toBe("image/png");
    expect(Array.from(new Uint8Array(image.bytes))).toEqual(png);
  });

  it("rejects an answer that is not an image of the four types", async () => {
    for (const response of [
      imageResponse("image/svg+xml", [1, 2, 3]),
      new Uint8Array([20, 0x69]).buffer,
      new ArrayBuffer(0),
      [1, 2, 3],
      "image/png",
    ]) {
      vi.mocked(invoke).mockResolvedValue(response);
      await expect(fetchLinkImage("https://example.com/cat.png")).rejects.toThrow("invalid");
    }
  });

  it("refuses a URL it cannot send before any call", async () => {
    await expect(fetchLinkImage("")).rejects.toThrow("url is invalid");
    await expect(fetchLinkImage(`https://example.com/${"a".repeat(4_096)}`)).rejects.toThrow(
      "url is invalid",
    );
    expect(invoke).not.toHaveBeenCalled();
  });
});
