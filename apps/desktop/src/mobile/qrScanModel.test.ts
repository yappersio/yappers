import { describe, expect, it } from "vitest";
import { classifyScannedQr } from "./qrScanModel";

describe("pairing code kind", () => {
  it("classifies_hubjoin_only_for_kind_join", () => {
    expect(classifyScannedQr("hubjoin:ybndrfg8", "join")).toBe("hubjoin:ybndrfg8");
    expect(classifyScannedQr("hubjoin:ybndrfg8", "pair")).toBeNull();
  });

  it("classifies_hubpair_only_for_kind_pair", () => {
    expect(classifyScannedQr("hubpair:ybndrfg8", "pair")).toBe("hubpair:ybndrfg8");
    expect(classifyScannedQr("hubpair:ybndrfg8", "join")).toBeNull();
  });

  it("UX-2: takes a typed short code in either pairing box, as the backend normalizes it", () => {
    for (const kind of ["pair", "join"] as const) {
      expect(classifyScannedQr("4XH2K-9MQ7R", kind)).toBe("4XH2K-9MQ7R");
      expect(classifyScannedQr(" 4xh2k 9mq7r ", kind)).toBe("4xh2k 9mq7r");
      expect(classifyScannedQr("4XH2K9MQ7R", kind)).toBe("4XH2K9MQ7R");
      expect(classifyScannedQr("4XH2K-9MQ7", kind)).toBeNull();
      expect(classifyScannedQr("4XH2K-9MQ7U", kind)).toBeNull();
    }
  });
});

describe("QR destination isolation", () => {
  it("fills only the matching form for short codes and signed link envelopes", () => {
    // Friend and Space codes share one form: the backend tells them apart (`code_wrong_kind`).
    expect(classifyScannedQr("4XH2K-9MQ7R", "friend")).toBe("4XH2K-9MQ7R");
    expect(classifyScannedQr("4XH2K-9MQ7R", "space")).toBe("4XH2K-9MQ7R");
    expect(classifyScannedQr("7K2P-9QXM", "space")).toBeNull();
    expect(classifyScannedQr("7K2P-9QXM", "friend")).toBeNull();
    expect(classifyScannedQr("hubfriend1:Abc_123", "friend")).toBe("hubfriend1:Abc_123");
    // A lookup code, a friend's or a Space's, in any spelling, goes to either form canonical.
    const lookup = "YAPPERS:AAAQEAYEAUDAOCAJBIFQYDIOB4";
    for (const kind of ["friend", "space"] as const) {
      expect(classifyScannedQr(lookup, kind)).toBe(lookup);
      expect(classifyScannedQr(` ${lookup.toLowerCase()} `, kind)).toBe(lookup);
      expect(classifyScannedQr("https://yapp.contact/#AAAQEAYEAUDAOCAJBIFQYDIOB4", kind)).toBe(lookup);
      expect(classifyScannedQr("https://yappers.io/#AAAQEAYEAUDAOCAJBIFQYDIOB4", kind)).toBeNull();
      expect(classifyScannedQr(lookup.slice(0, -1), kind)).toBeNull();
      expect(classifyScannedQr(lookup, "pair")).toBeNull();
    }
    expect(classifyScannedQr("yapjoin1:Abc_123", "space")).toBe("yapjoin1:Abc_123");
    expect(classifyScannedQr("https://yapp.contact/#yapjoin1:Abc_123", "space")).toBe("yapjoin1:Abc_123");
    expect(classifyScannedQr("https://yapp.contact/#yapjoin1:Abc_123", "friend")).toBeNull();
    expect(classifyScannedQr("https://yapp.contact/#hubfriend1:Abc_123", "friend")).toBe("hubfriend1:Abc_123");
    expect(classifyScannedQr("https://yapp.contact/#hubfriend1:Abc_123", "space")).toBeNull();
    expect(classifyScannedQr("yappers://spaces/join?link=yapjoin1%3AAbc_123", "space")).toBe("yapjoin1:Abc_123");
    expect(classifyScannedQr("hubpair:ybndrfg8", "pair")).toBe("hubpair:ybndrfg8");
    expect(classifyScannedQr("hubjoin:ybndrfg8", "pair")).toBeNull();
    expect(classifyScannedQr("hubjoin:ybndrfg8", "join")).toBe("hubjoin:ybndrfg8");
    expect(classifyScannedQr("hubpair:ybndrfg8", "join")).toBeNull();
    // The phone takes as long a pairing code as the backend does.
    const longest = `hubpair:${"y".repeat(2_048)}`;
    expect(classifyScannedQr(longest, "pair")).toBe(longest);
    expect(classifyScannedQr(`${longest}y`, "pair")).toBeNull();
    for (const kind of ["friend", "space", "pair"] as const) {
      expect(classifyScannedQr("https://example.org", kind)).toBeNull();
      expect(classifyScannedQr("yappers://devices", kind)).toBeNull();
      expect(classifyScannedQr("hubfriend1:Abc\n123", kind)).toBeNull();
      expect(classifyScannedQr("x".repeat(9001), kind)).toBeNull();
    }
    expect(classifyScannedQr("hubpair:ABC", "pair")).toBeNull();
    expect(classifyScannedQr("hubpair:ybndrfg8", "friend")).toBeNull();
    expect(classifyScannedQr("yapjoin1:Abc_123", "pair")).toBeNull();
  });
});
