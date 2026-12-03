import { describe, expect, it } from "vitest";

import type {
  ScopedJoinPreview,
  ScopedJoinPreviewDetails,
} from "../../bridge/linkPreviewBridge";

import { expiryPhrase, inviteCardFacts, type InviteCardState } from "./inviteCardModel";

const SPACE = "s".repeat(64);

const DETAILS: ScopedJoinPreviewDetails = {
  spaceName: "Harbour Club",
  memberCount: 41,
  onlineCount: 7,
  inviterName: "Mira",
  admission: "invite",
  expiresAtMs: 5_000_000,
  historyPolicy: "all",
};

function answer(
  status: ScopedJoinPreview["status"],
  patch: Partial<ScopedJoinPreview> = {},
): InviteCardState {
  return {
    kind: "answer",
    preview: {
      status,
      spaceId: SPACE,
      linkKind: "invite",
      linkText: "yapinvite1:AAAA",
      hintedName: null,
      details: DETAILS,
      ...patch,
    },
  };
}

describe("the card before an answer", () => {
  it("says only what kind of link it is when previews are off, and Join can be pressed", () => {
    expect(inviteCardFacts({ kind: "plain" })).toMatchObject({
      tone: "plain",
      name: null,
      action: "join",
      secondary: null,
    });
  });

  it("offers Join and Load preview beside it before anything was looked up", () => {
    expect(inviteCardFacts({ kind: "notAsked" })).toMatchObject({
      tone: "plain", action: "join", secondary: "load", privateLink: false,
    });
  });

  it("keeps Join pressable while a look is under way: it never waits for a preview", () => {
    expect(inviteCardFacts({ kind: "waiting" })).toMatchObject({
      tone: "waiting",
      action: "join",
      secondary: null,
    });
  });

  it("offers Join and Try again when the lookup itself failed", () => {
    expect(inviteCardFacts({ kind: "failed" })).toMatchObject({
      tone: "unreachable",
      action: "join",
      secondary: "retry",
    });
  });
});

describe("the card for each answer", () => {
  it("shows the Space, its members, who is online, the inviter and the end, with Join", () => {
    expect(inviteCardFacts(answer("open"))).toEqual({
      tone: "open",
      name: "Harbour Club",
      members: 41,
      online: 7,
      inviter: "Mira",
      expiresAtMs: 5_000_000,
      approval: false,
      historyPolicy: "all",
      spaceId: SPACE,
      action: "join",
      secondary: null,
      privateLink: false,
    });
  });

  it("says that joining needs approval when the Space asks a moderator", () => {
    const admitting = (admission: ScopedJoinPreviewDetails["admission"]) =>
      inviteCardFacts(answer("open", { details: { ...DETAILS, admission } }));
    expect(admitting("approval").approval).toBe(true);
    expect(admitting("open").approval).toBe(false);
  });

  it("carries a from-grant history policy so the surface can hide the line", () => {
    const fromGrant = inviteCardFacts(answer("open", {
      details: { ...DETAILS, historyPolicy: "fromGrant" },
    }));
    expect(fromGrant.historyPolicy).toBe("fromGrant");
    expect(inviteCardFacts(answer("open")).historyPolicy).toBe("all");
    expect(inviteCardFacts(answer("expired", { details: null })).historyPolicy).toBeNull();
  });

  it("keeps an unknown count unknown rather than zero", () => {
    const facts = inviteCardFacts(answer("open", { details: { ...DETAILS, onlineCount: null } }));
    expect(facts.online).toBeNull();
    expect(facts.members).toBe(41);
  });

  it("uses the name the link's device signed while the details are not known", () => {
    const facts = inviteCardFacts(answer("expired", { details: null, hintedName: "Harbour Club" }));
    expect(facts).toMatchObject({
      tone: "expired",
      name: "Harbour Club",
      members: null,
      action: null,
    });
    expect(inviteCardFacts(answer("invalid", { details: null, spaceId: null })).name).toBeNull();
  });

  it("names an unnamed group by the reader's fallback for its id", () => {
    const unnamed = answer("open", { details: { ...DETAILS, spaceName: "" } });
    expect(inviteCardFacts(unnamed, id => (id === SPACE ? "Aiko, Mert" : "Group chat")).name).toBe("Aiko, Mert");
    expect(inviteCardFacts(unnamed, () => "Grup sohbeti").name).toBe("Grup sohbeti");
    expect(inviteCardFacts(answer("open"), () => "Group chat").name).toBe("Harbour Club");
  });

  it("opens a Space the reader is in", () => {
    expect(inviteCardFacts(answer("alreadyMember"))).toMatchObject({
      tone: "member",
      action: "open",
      secondary: null,
    });
  });

  it("offers Join and Try again when nobody answered", () => {
    expect(inviteCardFacts(answer("unreachable", { details: null }))).toMatchObject({
      tone: "unreachable",
      action: "join",
      secondary: "retry",
    });
  });

  it("offers Join and Load preview for a link the backend would not dial unasked", () => {
    expect(inviteCardFacts(answer("needsClick", { details: null }))).toMatchObject({
      tone: "plain",
      action: "join",
      secondary: "load",
      privateLink: true,
    });
  });

  it("still offers Join when the link's device cannot answer previews", () => {
    expect(inviteCardFacts(answer("needsUpdate", { details: null }))).toMatchObject({
      tone: "needsUpdate", action: "join", secondary: null,
    });
  });

  it("offers nothing to press for an invitation that cannot be used", () => {
    for (const status of ["expired", "revoked", "notForYou", "invalid"] as const) {
      expect(inviteCardFacts(answer(status)), status).toMatchObject({ tone: status, action: null, secondary: null });
    }
  });
});

describe("when an invitation ends", () => {
  const now = 1_000_000;
  const at = (ms: number) => expiryPhrase(now + ms, now, "en-US");

  it("counts minutes, then hours, then days", () => {
    expect(at(5 * 60_000)).toBe("in 5 minutes");
    expect(at(30_000)).toBe("in 1 minute");
    expect(at(90 * 60_000)).toBe("in 2 hours");
    expect(at(47 * 3_600_000)).toBe("in 47 hours");
    expect(at(48 * 3_600_000)).toBe("in 2 days");
    expect(at(12 * 86_400_000)).toBe("in 12 days");
  });

  it("says nothing once it has ended", () => {
    expect(at(0)).toBeNull();
    expect(at(-5_000)).toBeNull();
  });

  it("speaks the reader's language", () => {
    expect(expiryPhrase(now + 5 * 60_000, now, "tr-TR")).toBe("5 dakika sonra");
  });
});
