import { describe, expect, it } from "vitest";

import type { ScopedMessageAttachment } from "../../../bridge/scopedMessageDto";
import { completeScopedSharedDownload, scopedSharedFileState } from "./ScopedSharedContent";

const FILE: ScopedMessageAttachment = { originOperationId: "f".repeat(64), fileName: "plan.pdf", mediaType: "application/pdf",
  ciphertextBytes: 100, plaintextBytes: 90, state: "not_downloaded" };
const DONE = { ok: true, waiting: false } as const;

describe("scoped shared-content download completion", () => {
  it.each(["Activity hidden", "account changed", "descriptor changed"])(
    "clears a departed request after %s without leaving its retained spinner or touching the new request",
    () => {
      const held = new Map<string, { kind: "downloading" }>([
        ["old-account:old-descriptor", { kind: "downloading" }],
        ["new-account:new-descriptor", { kind: "downloading" }],
      ]);
      const settled = completeScopedSharedDownload(held, "old-account:old-descriptor", DONE, false, FILE);
      expect(settled.has("old-account:old-descriptor")).toBe(false);
      expect(settled.get("new-account:new-descriptor")).toEqual({ kind: "downloading" });
      expect(held.has("old-account:old-descriptor")).toBe(true);
    },
  );

  it("keeps current manual success and error feedback tied to that request", () => {
    const held = new Map<string, { kind: "downloading" }>([["current", { kind: "downloading" }]]);
    expect(completeScopedSharedDownload(held, "current", DONE, true, FILE).get("current"))
      .toEqual({ kind: "available" });
    expect(completeScopedSharedDownload(held, "current", { ok: false, errorCode: "attachment_fetch_intent_changed" }, true, FILE).get("current"))
      .toEqual({ kind: "failed", code: "attachment_fetch_intent_changed" });
  });

  it("says a queued download waits, then whatever the channel says once it is read again", () => {
    const held = completeScopedSharedDownload(new Map(), "file", { ok: true, waiting: true }, true, FILE).get("file");
    expect(scopedSharedFileState(FILE, held)).toBe("waiting");
    expect(scopedSharedFileState({ ...FILE, state: "waiting" }, held)).toBe("waiting");
    // It arrived, or its wait was cancelled elsewhere.
    expect(scopedSharedFileState({ ...FILE, state: "available" }, held)).toBe("available");
    expect(scopedSharedFileState({ ...FILE }, held)).toBe("downloadable");
  });
});
