import { describe, expect, it } from "vitest";

import { completeScopedSharedDownload } from "./ScopedSharedContent";

describe("scoped shared-content download completion", () => {
  it.each(["Activity hidden", "account changed", "descriptor changed"])(
    "clears a departed request after %s without leaving its retained spinner or touching the new request",
    () => {
      const held = new Map<string, { kind: "downloading" }>([
        ["old-account:old-descriptor", { kind: "downloading" }],
        ["new-account:new-descriptor", { kind: "downloading" }],
      ]);
      const settled = completeScopedSharedDownload(held, "old-account:old-descriptor", { ok: true }, false);
      expect(settled.has("old-account:old-descriptor")).toBe(false);
      expect(settled.get("new-account:new-descriptor")).toEqual({ kind: "downloading" });
      expect(held.has("old-account:old-descriptor")).toBe(true);
    },
  );

  it("keeps current manual success and error feedback tied to that request", () => {
    const held = new Map<string, { kind: "downloading" }>([["current", { kind: "downloading" }]]);
    expect(completeScopedSharedDownload(held, "current", { ok: true }, true).get("current"))
      .toEqual({ kind: "available" });
    expect(completeScopedSharedDownload(held, "current", { ok: false, errorCode: "attachment_fetch_intent_changed" }, true).get("current"))
      .toEqual({ kind: "failed", code: "attachment_fetch_intent_changed" });
  });
});
