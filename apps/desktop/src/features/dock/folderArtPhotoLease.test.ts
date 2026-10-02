import { describe, expect, it } from "vitest";

import { createFolderArtPhotoLease, type ObjectUrls } from "./folderArtPhotoLease";
import { decodeFolderArtPhoto } from "./folderArtStore";

function png(side: number) {
  const bytes = new Uint8Array(33);
  bytes.set([137, 80, 78, 71, 13, 10, 26, 10]);
  bytes.set([73, 72, 68, 82], 12);
  new DataView(bytes.buffer).setUint32(8, 13);
  new DataView(bytes.buffer).setUint32(16, side);
  new DataView(bytes.buffer).setUint32(20, side);
  return `data:image/png;base64,${btoa(String.fromCharCode(...bytes))}`;
}

function objectUrls() {
  const live = new Map<string, Blob>();
  const created: Blob[] = [];
  const revoked: string[] = [];
  const urls: ObjectUrls = {
    create(blob) {
      const url = `blob:folder-art/${created.length + 1}`;
      created.push(blob);
      live.set(url, blob);
      return url;
    },
    revoke(url) {
      revoked.push(url);
      live.delete(url);
    },
  };
  return { urls, live, created, revoked };
}

describe("the folder photo's blob lease", () => {
  it("lends one blob: URL with the stored photo's bytes and type, kept while the value stays", async () => {
    const { urls, live, created } = objectUrls();
    const lease = createFolderArtPhotoLease(urls);
    const url = lease.show(png(128));
    expect(url).toBe("blob:folder-art/1");
    expect(lease.show(png(128))).toBe(url);
    expect(created).toHaveLength(1);
    expect(created[0].type).toBe("image/png");
    const bytes = new Uint8Array(await created[0].arrayBuffer());
    expect(Array.from(bytes.slice(0, 8))).toEqual([137, 80, 78, 71, 13, 10, 26, 10]);
    expect([...live.keys()]).toEqual([url]);
  });

  it("revokes the old URL when the stored value changes, and lends one for the new value", () => {
    const { urls, live, revoked } = objectUrls();
    const lease = createFolderArtPhotoLease(urls);
    const first = lease.show(png(128));
    const second = lease.show(png(64));
    expect(second).toBe("blob:folder-art/2");
    expect(revoked).toEqual([first]);
    expect([...live.keys()]).toEqual([second]);

    // Going back to no photo (an icon chosen, the art removed) lends nothing.
    expect(lease.show(null)).toBeNull();
    expect(revoked).toEqual([first, second]);
    expect(live.size).toBe(0);
  });

  it("revokes what it lent once the glyph goes, and only once", () => {
    const { urls, live, revoked } = objectUrls();
    const lease = createFolderArtPhotoLease(urls);
    const url = lease.show(png(128));
    lease.release();
    lease.release();
    expect(revoked).toEqual([url]);
    expect(live.size).toBe(0);
    // A remount (React's strict double effect) lends a fresh URL.
    expect(lease.show(png(128))).toBe("blob:folder-art/2");
  });

  it("falls back to the folder for a stored value that does not decode, lending nothing", () => {
    const { urls, created } = objectUrls();
    const lease = createFolderArtPhotoLease(urls);
    const invalid = [
      "data:image/svg+xml;base64,PHN2Zz48L3N2Zz4=",
      "data:image/png;base64,not base64",
      png(128).replace("data:image/png", "data:image/jpeg"),
      png(600),
      `data:image/png;base64,${btoa("not a png at all")}`,
      "blob:folder-art/elsewhere",
      "https://example.invalid/photo.png",
    ];
    for (const value of invalid) {
      expect(decodeFolderArtPhoto(value)).toBeNull();
      expect(lease.show(value)).toBeNull();
    }
    expect(created).toHaveLength(0);
    // A valid value after an invalid one is lent as usual.
    expect(lease.show(png(128))).toBe("blob:folder-art/1");
  });
});
