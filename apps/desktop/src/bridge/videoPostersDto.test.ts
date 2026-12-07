import { describe, expect, it } from "vitest";

import { parseVideoPosters } from "./scopedMessageDto";

describe("parseVideoPosters", () => {
  it("reads exact pairs of byte-sized indexes", () => {
    expect(parseVideoPosters([{ video: 0, poster: 1 }, { video: 2, poster: 255 }]))
      .toEqual([{ video: 0, poster: 1 }, { video: 2, poster: 255 }]);
  });

  it("refuses anything else", () => {
    for (const bad of [[], "x", [{ video: 0 }], [{ video: 0, poster: 1, extra: 1 }], [{ video: -1, poster: 1 }],
      [{ video: 0, poster: 256 }], [{ video: 0.5, poster: 1 }], Array.from({ length: 9 }, () => ({ video: 0, poster: 1 }))]) {
      expect(() => parseVideoPosters(bad)).toThrow();
    }
  });
});
