import { describe, expect, it } from "vitest";
import { classifyScannedQr } from "./qrScanModel";

describe("QR destination isolation", () => {
  it("fills only the matching form for short codes and signed link envelopes", () => {
    // Friend and Space codes share one form: the backend tells them apart (`code_wrong_kind`).
    expect(classifyScannedQr("4XH2K-9MQ7R", "friend")).toBe("4XH2K-9MQ7R");
    expect(classifyScannedQr("4XH2K-9MQ7R", "space")).toBe("4XH2K-9MQ7R");
    expect(classifyScannedQr("7K2P-9QXM", "space")).toBeNull();
    expect(classifyScannedQr("7K2P-9QXM", "friend")).toBeNull();
    expect(classifyScannedQr("hubfriend2:Abc_123", "friend")).toBe("hubfriend2:Abc_123");
    const permanent = `yapcode1:${"Yp".repeat(35)}`;
    expect(classifyScannedQr(permanent, "friend")).toBe(permanent);
    expect(classifyScannedQr(permanent, "space")).toBeNull();
    expect(classifyScannedQr("yapjoin1:Abc_123", "space")).toBe("yapjoin1:Abc_123");
    expect(classifyScannedQr("yappers://spaces/join?link=yapjoin1%3AAbc_123", "space")).toBe("yapjoin1:Abc_123");
    expect(classifyScannedQr("hubpair:ybndrfg8", "pair")).toBe("hubpair:ybndrfg8");
    for (const kind of ["friend", "space", "pair"] as const) {
      expect(classifyScannedQr("https://example.org", kind)).toBeNull();
      expect(classifyScannedQr("yappers://devices", kind)).toBeNull();
      expect(classifyScannedQr("hubfriend2:Abc\n123", kind)).toBeNull();
      expect(classifyScannedQr("x".repeat(9001), kind)).toBeNull();
    }
    expect(classifyScannedQr("hubpair:ABC", "pair")).toBeNull();
    expect(classifyScannedQr("hubpair:ybndrfg8", "friend")).toBeNull();
    expect(classifyScannedQr("yapjoin1:Abc_123", "pair")).toBeNull();
  });
});
