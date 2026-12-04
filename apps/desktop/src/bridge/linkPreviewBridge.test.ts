import { invoke } from "@tauri-apps/api/core";
import { beforeEach, describe, expect, it, vi } from "vitest";

import * as bridge from "./linkPreviewBridge";
import { linkPreviewPrepare, scopedPreviewJoin } from "./linkPreviewBridge";

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(),
}));

const SPACE_ID = "ab".repeat(32);
const DETAILS = {
  spaceName: "Book club",
  memberCount: 12,
  onlineCount: 3,
  inviterName: "Ada",
  admission: "invite",
  expiresAtMs: 1_800_000_000_000,
  historyPolicy: "all",
};
const OPEN = {
  status: "open",
  spaceId: SPACE_ID,
  linkKind: "invite",
  linkText: "yapinvite1:AAAA",
  hintedName: "Book club",
  details: DETAILS,
};
const NO_LINK = {
  status: "invalid",
  spaceId: null,
  linkKind: null,
  linkText: null,
  hintedName: null,
  details: null,
};

beforeEach(() => {
  vi.mocked(invoke).mockReset();
});

describe("the Space join preview", () => {
  it("passes the input as typed and reads an open preview", async () => {
    vi.mocked(invoke).mockResolvedValue(OPEN);
    await expect(scopedPreviewJoin("7k2p 9qxm")).resolves.toEqual(OPEN);
    expect(invoke).toHaveBeenCalledWith("scoped_preview_join", {
      linkOrCode: "7k2p 9qxm",
      userAsked: false,
      fromFriend: null,
    });
  });

  it("asks the backend to dial only when the user asked (M-06)", async () => {
    vi.mocked(invoke).mockResolvedValue({ ...OPEN, status: "needsClick", details: null });
    await expect(scopedPreviewJoin("yapinvite1:AAAA")).resolves.toMatchObject({
      status: "needsClick",
    });
    vi.mocked(invoke).mockResolvedValue(OPEN);
    await expect(scopedPreviewJoin("yapinvite1:AAAA", true)).resolves.toEqual(OPEN);
    expect(invoke).toHaveBeenLastCalledWith("scoped_preview_join", {
      linkOrCode: "yapinvite1:AAAA",
      userAsked: true,
      fromFriend: null,
    });
    await scopedPreviewJoin("yapinvite1:AAAA", false, "a".repeat(64));
    expect(invoke).toHaveBeenLastCalledWith("scoped_preview_join", {
      linkOrCode: "yapinvite1:AAAA",
      userAsked: false,
      fromFriend: "a".repeat(64),
    });
    await expect(scopedPreviewJoin("yapinvite1:AAAA", false, "not an id")).rejects.toThrow();
  });

  it("reads every verdict, with details only where they belong", async () => {
    const member = { ...OPEN, status: "alreadyMember" };
    const memberOffline = { ...OPEN, status: "alreadyMember", details: null };
    const closed = ["expired", "revoked", "notForYou", "unreachable", "needsUpdate", "needsClick"].map((status) => ({
      ...OPEN,
      status,
      details: null,
    }));
    for (const preview of [member, memberOffline, ...closed, NO_LINK]) {
      vi.mocked(invoke).mockResolvedValue(preview);
      await expect(scopedPreviewJoin("yapinvite1:AAAA")).resolves.toEqual(preview);
    }
    const unreachableCode = { ...NO_LINK, status: "unreachable" };
    vi.mocked(invoke).mockResolvedValue(unreachableCode);
    await expect(scopedPreviewJoin("7K2P9-QXMAB")).resolves.toEqual(unreachableCode);
  });

  it("reads all, fromGrant and an unstated history policy", async () => {
    for (const historyPolicy of ["all", "fromGrant", null] as const) {
      const preview = { ...OPEN, details: { ...DETAILS, historyPolicy } };
      vi.mocked(invoke).mockResolvedValue(preview);
      await expect(scopedPreviewJoin("yapinvite1:AAAA")).resolves.toMatchObject({
        details: { historyPolicy },
      });
    }
  });

  it("accepts an unnamed group's empty name", async () => {
    vi.mocked(invoke).mockResolvedValue({ ...OPEN, details: { ...DETAILS, spaceName: "" } });
    await expect(scopedPreviewJoin("yapinvite1:AAAA")).resolves.toMatchObject({ details: { spaceName: "" } });
  });

  it("rejects a preview whose parts disagree", async () => {
    for (const preview of [
      { ...OPEN, details: null },
      { ...OPEN, status: "revoked" },
      { ...OPEN, linkKind: null },
      { ...NO_LINK, hintedName: "Book club" },
      { ...OPEN, status: "joined" },
      { ...OPEN, spaceId: "not an id" },
      { ...OPEN, details: { ...DETAILS, onlineCount: 13 } },
      { ...OPEN, details: { ...DETAILS, admission: "maybe" } },
      { ...OPEN, details: { ...DETAILS, historyPolicy: "from_grant" } },
      { ...OPEN, details: { ...DETAILS, spaceName: 7 } },
      { ...OPEN, extra: 1 },
    ]) {
      vi.mocked(invoke).mockResolvedValue(preview);
      await expect(scopedPreviewJoin("yapinvite1:AAAA")).rejects.toThrow("invalid");
    }
  });
});

describe("the sender-built link preview", () => {
  it("asks the host to prepare the link being typed, with nothing else", async () => {
    vi.mocked(invoke).mockResolvedValue(null);
    await expect(linkPreviewPrepare("https://example.com/a")).resolves.toBeUndefined();
    expect(invoke).toHaveBeenCalledWith("link_preview_prepare", { url: "https://example.com/a" });
  });

  it("no longer exports the receiver-side fetches", () => {
    for (const name of ["fetchLinkImage", "fetchLinkMetadata", "fetchLinkMedia"]) {
      expect(name in bridge).toBe(false);
    }
  });
});
