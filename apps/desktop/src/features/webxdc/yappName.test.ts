import { describe, expect, it } from "vitest";

import { NEUTRAL_YAPP_NAME, posesAsProduct, shownYappName } from "./yappName";

describe("a Yapp's shown name", () => {
  it.each(["Yappers", "yappers", "YAPPERS Team", "Yapers", "Y4ppers", "Yаppers", "Ｙａｐｐｅｒｓ", "Y.a.p.p.e.r.s", "Official Yappers", "Yáppérs", "Yappe\u0301rs", "ⓨⓐⓟⓟⓔⓡⓢ", "𝐘𝐚𝐩𝐩𝐞𝐫𝐬"])(
    "never poses as the product: %s",
    (name) => {
      expect(posesAsProduct(name)).toBe(true);
      expect(shownYappName(name)).toBe(NEUTRAL_YAPP_NAME);
    },
  );

  it.each(["Events", "Yapp poll", "Happy papers", "Alice"])("keeps an ordinary name: %s", (name) => {
    expect(shownYappName(name)).toBe(name);
  });
});
