import { describe, expect, it } from "vitest";

import type { ScopedSpacePresence } from "../../bridge/scopedPresenceBridge";

import { attachmentWaitCause, senderOnline } from "./attachmentWaitCause";

const presence = (online: boolean): ScopedSpacePresence => ({
  sharing: true,
  members: [{ accountId: "a", online, lastSeenMs: null, link: null }],
});

describe("attachment wait cause", () => {
  it("names no network first, then an offline sender, and only then offers Retry", () => {
    expect(attachmentWaitCause(false, true)).toEqual({ cause: "network", retryHelps: false });
    expect(attachmentWaitCause(true, false)).toEqual({ cause: "sender", retryHelps: false });
    expect(attachmentWaitCause(true, true)).toEqual({ cause: "holders", retryHelps: true });
    expect(attachmentWaitCause(true, null)).toEqual({ cause: "holders", retryHelps: true });
  });

  it("reads the sender's presence, null when unknown", () => {
    expect(senderOnline(presence(false), "a")).toBe(false);
    expect(senderOnline(presence(true), "a")).toBe(true);
    expect(senderOnline(presence(true), "b")).toBeNull();
    expect(senderOnline(null, "a")).toBeNull();
    expect(senderOnline(presence(true), undefined)).toBeNull();
  });
});
