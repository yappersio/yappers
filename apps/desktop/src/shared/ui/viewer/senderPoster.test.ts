import { describe, expect, it, vi } from "vitest";

import { posterPairs, senderPosterUrl, type PosterFileRef } from "./senderPoster";

describe("posterPairs", () => {
  it("names the poster of each video and hides the poster files", () => {
    const pairs = posterPairs([{ video: 0, poster: 1 }, { video: 2, poster: 3 }], 4);
    expect(pairs.posterOf(0)).toBe(1);
    expect(pairs.posterOf(2)).toBe(3);
    expect(pairs.posterOf(1)).toBeUndefined();
    expect([0, 1, 2, 3].map((index) => pairs.isPoster(index))).toEqual([false, true, false, true]);
  });

  it("ignores a pair that names a missing or an already named attachment", () => {
    const pairs = posterPairs([{ video: 0, poster: 5 }, { video: 0, poster: 1 }, { video: 2, poster: 1 }, { video: 2, poster: 2 }], 3);
    expect(pairs.posterOf(0)).toBe(1);
    expect(pairs.posterOf(2)).toBeUndefined();
    expect(pairs.isPoster(1)).toBe(true);
    expect(pairs.isPoster(2)).toBe(false);
  });

  it("hides nothing without pairs", () => {
    expect(posterPairs(undefined, 3).isPoster(1)).toBe(false);
    expect(posterPairs([], 3).posterOf(0)).toBeUndefined();
  });
});

function ref(over: Partial<PosterFileRef> = {}): PosterFileRef {
  return {
    identity: "a:b:c:d",
    automaticDownloadId: "dm:d",
    available: true,
    downloadable: false,
    expected: { fileName: "poster.jpg", mediaType: "image/jpeg", plaintextBytes: 100 },
    download: vi.fn(async () => true),
    thumbnail: vi.fn(async () => "blob:poster"),
    ...over,
  };
}

describe("senderPosterUrl", () => {
  const live = () => true;

  it("takes the poster file's picture from the file when it is here, with no fetch", async () => {
    const file = ref();
    expect(await senderPosterUrl(file, true, live)).toBe("blob:poster");
    expect(file.download).not.toHaveBeenCalled();
  });

  it("fetches a small poster that is not here yet, when the photo policy allows it", async () => {
    const file = ref({ available: false, downloadable: true });
    expect(await senderPosterUrl(file, true, live)).toBe("blob:poster");
    expect(file.download).toHaveBeenCalledWith("automatic", file.expected);
  });

  it("has no poster when the policy refuses the fetch, the file cannot be fetched, or the fetch fails", async () => {
    const refused = ref({ available: false, downloadable: true });
    expect(await senderPosterUrl(refused, false, live)).toBeNull();
    const unfetchable = ref({ available: false, downloadable: false });
    expect(await senderPosterUrl(unfetchable, true, live)).toBeNull();
    const failing = ref({ available: false, downloadable: true, download: vi.fn(async () => false) });
    expect(await senderPosterUrl(failing, true, live)).toBeNull();
    for (const file of [refused, unfetchable, failing]) expect(file.thumbnail).not.toHaveBeenCalled();
  });

  it("stops after the fetch when the tile has gone", async () => {
    const file = ref({ available: false, downloadable: true });
    expect(await senderPosterUrl(file, true, () => false)).toBeNull();
    expect(file.thumbnail).not.toHaveBeenCalled();
  });
});
