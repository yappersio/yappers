import { describe, expect, it } from "vitest";
import { classifyScannedQr } from "./qrScanModel";

describe("QR destination isolation", () => {
  it("fills only the matching form for short codes and signed link envelopes", () => {
    expect(classifyScannedQr("4XH2K-9MQ7R", "friend")).toBe("4XH2K-9MQ7R");
    expect(classifyScannedQr("4XH2K-9MQ7R", "space")).toBeNull();
    expect(classifyScannedQr("7K2P-9QXM", "space")).toBe("7K2P-9QXM");
    expect(classifyScannedQr("7K2P-9QXM", "friend")).toBeNull();
    expect(classifyScannedQr("hubfriend2:Abc_123", "friend")).toBe("hubfriend2:Abc_123");
    expect(classifyScannedQr("hubjoin1:Abc_123", "space")).toBe("hubjoin1:Abc_123");
    expect(classifyScannedQr("iroh-hub://spaces/join?link=hubjoin1%3AAbc_123", "space")).toBe("hubjoin1:Abc_123");
    expect(classifyScannedQr("hubpair:ybndrfg8", "pair")).toBe("hubpair:ybndrfg8");
    for (const kind of ["friend", "space", "pair"] as const) {
      expect(classifyScannedQr("https://example.org", kind)).toBeNull();
      expect(classifyScannedQr("iroh-hub://devices", kind)).toBeNull();
      expect(classifyScannedQr("hubfriend2:Abc\n123", kind)).toBeNull();
      expect(classifyScannedQr("x".repeat(9001), kind)).toBeNull();
    }
    expect(classifyScannedQr("hubpair:ABC", "pair")).toBeNull();
    expect(classifyScannedQr("hubpair:ybndrfg8", "friend")).toBeNull();
    expect(classifyScannedQr("hubjoin1:Abc_123", "pair")).toBeNull();
  });
});
