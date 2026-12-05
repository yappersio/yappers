import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it, vi } from "vitest";

import type { ScopedJoinPreviewStatus } from "../../bridge/linkPreviewBridge";
import { enCatalog } from "../../i18n/catalogs/en";
import { trCatalog } from "../../i18n/catalogs/tr";
import { I18nProvider } from "../../i18n/I18nProvider";
import { byRole, parseMarkup, textContent, type MarkupNode } from "../../test/markup";

import { inviteCardFacts, type InviteCardState } from "./inviteCardModel";
import {
  InviteCardView,
  inviteCardAutoLoads,
  inviteCardLines,
  inviteCardNote,
  inviteCardState,
} from "./SpaceInviteCard";
import type { JoinPreviewAccess } from "./linkPreviewsSettingsStore";

const text = enCatalog.messageBody.invite;
const NOW = 1_000_000;
const SPACE = "s".repeat(64);

type Status = ScopedJoinPreviewStatus;

const preview = (status: Status, details: boolean): InviteCardState => ({
  kind: "answer",
  preview: {
    status,
    spaceId: SPACE,
    linkKind: "invite",
    linkText: "yapinvite1:AAAA",
    hintedName: null,
    details: details
      ? {
          spaceName: "Harbour Club",
          memberCount: 41,
          onlineCount: 7,
          inviterName: "Mira",
          admission: "approval",
          expiresAtMs: NOW + 5 * 60_000,
          historyPolicy: "all",
        }
      : null,
  },
});

interface DrawOptions {
  locale?: "en" | "tr";
  kind?: "invite" | "join";
  busy?: boolean;
  showHistory?: boolean;
  note?: string | null;
  own?: boolean;
  icon?: React.ReactNode;
}

/** The card as markup. */
function draw(state: InviteCardState, options: DrawOptions = {}): string {
  return renderToStaticMarkup(
    <I18nProvider initialPreference={options.locale ?? "en"} systemLanguages={["en"]}>
      <InviteCardView
        facts={inviteCardFacts(state)}
        kind={options.kind ?? "invite"}
        busy={options.busy ?? false}
        nowMs={NOW}
        onAction={vi.fn()}
        showHistory={options.showHistory ?? false}
        note={options.note ?? null}
        own={options.own}
        icon={options.icon}
      />
    </I18nProvider>,
  );
}

function all(html: string, match: (node: MarkupNode) => boolean): MarkupNode[] {
  const found: MarkupNode[] = [];
  const visit = (node: MarkupNode) => {
    if (node.tag !== "#text" && match(node)) found.push(node);
    for (const child of node.children) visit(child);
  };
  visit(parseMarkup(html));
  return found;
}

/** Whether the card's Join can be pressed: present, not disabled. */
function joinEnabled(html: string): boolean {
  const join = all(html, (node) => node.tag === "button" && textContent(node) === "Join")[0];
  if (join === undefined) return false;
  return join.attrs["disabled"] === undefined && join.attrs["aria-disabled"] !== "true";
}

const card = (html: string) => all(html, (node) => node.attrs["data-part"] === "root")[0]!;
const buttons = (html: string) => all(html, (node) => node.tag === "button");
const parts = (html: string, part: string) =>
  all(
    html,
    (node) => node.attrs["data-scope"] === "messages-invite" && node.attrs["data-part"] === part,
  );

describe("the words on a card", () => {
  it("names the Space, counts its people, and says who invited and when it ends", () => {
    const facts = inviteCardFacts(preview("open", true));
    expect(inviteCardLines(facts, "invite", text, NOW, "en-US")).toEqual({
      title: "Harbour Club",
      lines: [
        "41 members \u{b7} 7 online",
        "Invited by Mira \u{b7} Joining needs approval \u{b7} Expires in 5 minutes",
      ],
      status: null,
    });
  });

  it("says 'Shared by' for a join link and leaves out what it does not know", () => {
    const facts = inviteCardFacts({
      kind: "answer",
      preview: {
        status: "open",
        spaceId: SPACE,
        linkKind: "join",
        linkText: "yapjoin1:AAAA",
        hintedName: null,
        details: {
          spaceName: "Harbour Club",
          memberCount: 1,
          onlineCount: null,
          inviterName: "Mira",
          admission: "open",
          expiresAtMs: null,
          historyPolicy: "all",
        },
      },
    });
    expect(inviteCardLines(facts, "join", text, NOW, "en-US")).toEqual({
      title: "Harbour Club",
      lines: ["1 member", "Shared by Mira"],
      status: null,
    });
  });

  it("leaves out the end of an invitation that has ended by the time it is drawn", () => {
    const facts = inviteCardFacts(preview("open", true));
    const late = inviteCardLines(facts, "invite", text, NOW + 10 * 60_000, "en-US");
    expect(late.lines.join(" ")).not.toContain("Expires");
  });

  it("says the kind of link where nothing else is known", () => {
    const plain = inviteCardFacts({ kind: "plain" });
    expect(inviteCardLines(plain, "invite", text, NOW, "en-US")).toEqual({
      title: "Space invitation",
      lines: ["Personal invite link"],
      status: null,
    });
    expect(inviteCardLines(plain, "join", text, NOW, "en-US").lines).toEqual(["Space join link"]);
    const notAsked = inviteCardFacts({ kind: "notAsked" });
    expect(notAsked).toMatchObject({ action: "join", secondary: "load" });
    expect(inviteCardLines(notAsked, "invite", text, NOW, "en-US").lines).toEqual([
      "Personal invite link",
    ]);
    const waiting = inviteCardFacts({ kind: "waiting" });
    expect(inviteCardLines(waiting, "invite", text, NOW, "en-US").lines).toEqual([
      "Looking up this invitation\u{2026}",
    ]);
  });

  it("gives every state that cannot be used a name and a reason", () => {
    for (const status of ["expired", "revoked", "notForYou", "invalid", "unreachable"] as const) {
      const facts = inviteCardFacts(preview(status, false));
      const lines = inviteCardLines(facts, "invite", text, NOW, "en-US");
      expect(lines.status, status).toBe(text.states[status]);
      expect(lines.lines, status).toEqual([text.details[status]]);
    }
  });

  it("says a member is a member", () => {
    const facts = inviteCardFacts(preview("alreadyMember", true));
    const lines = inviteCardLines(facts, "invite", text, NOW, "en-US");
    expect(lines.status).toBe("You're a member");
    expect(lines.title).toBe("Harbour Club");
  });
});

describe("the card as a group", () => {
  it("is a group named by the Space, with a Join button named for it", () => {
    const html = draw(preview("open", true));
    expect(card(html).attrs["role"]).toBe("group");
    expect(card(html).attrs["aria-label"]).toBe("Harbour Club");
    expect(card(html).attrs["data-tone"]).toBe("open");
    const join = byRole(html, "button", "Join Harbour Club")!;
    expect(join.attrs["disabled"]).toBeUndefined();
    expect(textContent(join)).toBe("Join");
  });

  it("keeps Join pressable while the preview loads", () => {
    const html = draw({ kind: "waiting" });
    expect(card(html).attrs["aria-busy"]).toBe("true");
    expect(buttons(html)).toHaveLength(1);
    expect(joinEnabled(html)).toBe(true);
  });

  it("marks the look busy while it is under way, never Join", () => {
    const html = draw(preview("unreachable", false), { busy: true });
    expect(card(html).attrs["aria-busy"]).toBe("true");
    expect(byRole(html, "button", "Try again")?.attrs["aria-busy"]).toBe("true");
    expect(byRole(html, "button", "Join Space invitation")?.attrs["aria-busy"]).toBeUndefined();
  });

  it("opens a Space the reader is in, and says so", () => {
    const html = draw(preview("alreadyMember", true));
    expect(textContent(byRole(html, "button", "Open Harbour Club")!)).toBe("Open");
    expect(textContent(parts(html, "status")[0]!)).toBe("You're a member");
  });

  it("has no button for an invitation that cannot be used, only the state", () => {
    for (const status of ["expired", "revoked", "notForYou", "invalid"] as const) {
      const html = draw(preview(status, false));
      expect(buttons(html), status).toHaveLength(0);
      expect(textContent(parts(html, "status")[0]!), status).toBe(text.states[status]);
      expect(card(html).attrs["data-tone"], status).toBe(status);
    }
  });

  it("offers Try again beside Join where nobody answered, and where the lookup failed", () => {
    for (const state of [preview("unreachable", false), { kind: "failed" } as InviteCardState]) {
      const html = draw(state);
      expect(byRole(html, "button", "Try again")).not.toBeNull();
      expect(joinEnabled(html)).toBe(true);
      expect(textContent(parts(html, "status")[0]!)).toBe("Unreachable");
    }
  });

  it("asks nothing when an ordinary card appears, and offers Join with Load preview beside it", () => {
    const html = draw({ kind: "notAsked" });
    expect(byRole(html, "button", "Load preview")).not.toBeNull();
    expect(joinEnabled(html)).toBe(true);
    expect(textContent(parts(html, "detail")[0]!)).toBe("Personal invite link");
    expect(card(html).attrs["data-tone"]).toBe("plain");
  });

  it("offers Join and Load preview for a link it would not dial unasked, and says why", () => {
    const html = draw(preview("needsClick", false));
    expect(byRole(html, "button", "Load preview")).not.toBeNull();
    expect(joinEnabled(html)).toBe(true);
    expect(textContent(parts(html, "detail")[0]!)).toBe(
      "Private link. Load its preview.",
    );
    expect(card(html).attrs["data-tone"]).toBe("plain");
  });

  it("keeps a Space name in its own direction, and marks it as user text", () => {
    const named = (spaceName: string) =>
      draw({
        kind: "answer",
        preview: {
          status: "open",
          spaceId: SPACE,
          linkKind: "invite",
          linkText: "yapinvite1:AAAA",
          hintedName: null,
          details: {
            spaceName,
            memberCount: 3,
            onlineCount: null,
            inviterName: null,
            admission: "open",
            expiresAtMs: null,
            historyPolicy: "all",
          },
        },
      });
    const arabic = parts(named("\u{645}\u{646}\u{632}\u{644}"), "title")[0]!;
    expect(arabic.attrs["dir"]).toBe("auto");
    expect(arabic.attrs["lang"]).toBeUndefined();
    expect(parts(named("\u{131}\u{15f}\u{131}k"), "title")[0]?.attrs["data-user-text"]).toBe("");
  });

  it("offers the join history line only where the card can join, in the reader's language", () => {
    const en = draw(preview("open", true), { showHistory: true });
    const history = parts(en, "history")[0]!;
    expect(textContent(history)).toContain(enCatalog.scopedSpaces.joinHistoryLast30Days);
    const checked = all(en, (node) => node.attrs.role === "radio" && node.attrs["aria-checked"] === "true");
    expect(checked).toHaveLength(1);
    expect(textContent(checked[0]!)).toBe(enCatalog.scopedSpaces.joinHistoryLast30Days);
    const tr = draw(preview("open", true), { locale: "tr", showHistory: true });
    expect(textContent(parts(tr, "history")[0]!)).toContain(trCatalog.scopedSpaces.joinHistoryLast30Days);
    expect(parts(draw(preview("alreadyMember", true)), "history")).toHaveLength(0);
    expect(parts(draw({ kind: "waiting" }), "history")).toHaveLength(0);
  });

  it("leaves the history line out when joiners hold from their grant", () => {
    const base = preview("open", true);
    if (base.kind !== "answer" || base.preview.details === null) throw new Error("open details");
    const fromGrant: InviteCardState = {
      kind: "answer",
      preview: {
        ...base.preview,
        details: { ...base.preview.details, historyPolicy: "fromGrant" },
      },
    };
    expect(parts(draw(fromGrant, { showHistory: true }), "history")).toHaveLength(0);
    expect(parts(draw(fromGrant), "detail").map(textContent).join(" ")).not.toContain(
      enCatalog.scopedSpaces.joinHistoryLabel,
    );
  });

  it("speaks Turkish when the reader does", () => {
    const html = draw(preview("open", true), { locale: "tr" });
    const join = byRole(html, "button", "Kat\u{131}l: Harbour Club")!;
    expect(textContent(join)).toBe("Kat\u{131}l");
    expect(textContent(parts(html, "detail")[0]!)).toBe("41 \u{fc}ye \u{b7} 7 \u{e7}evrimi\u{e7}i");
    const expired = draw(preview("expired", false), { locale: "tr" });
    expect(textContent(parts(expired, "status")[0]!)).toBe("S\u{fc}resi doldu");
  });
});

describe("an invite a friend sent in a direct message", () => {
  const notice = enCatalog.scopedSpaces.joinPreviewNotice;
  /** The card as a friend's DM draws it before any answer, with what it does on its own. */
  function friendCard(previews: boolean, access: JoinPreviewAccess, busy: boolean) {
    const autoLoads = inviteCardAutoLoads({ ownsSession: true, previews, fromFriend: true, hasAnswer: false });
    const html = draw(inviteCardState(previews, busy, null), {
      note: inviteCardNote(previews, access, notice),
    });
    return { autoLoads, html };
  }

  it("with previews on: loads its preview by itself and shows Join, enabled, with no click", () => {
    const shown = friendCard(true, "allowed", false);
    expect(shown.autoLoads).toBe(true);
    expect(joinEnabled(shown.html)).toBe(true);
    // While that look runs, Join stays pressable.
    const loading = friendCard(true, "allowed", true);
    expect(joinEnabled(loading.html)).toBe(true);
    expect(card(loading.html).attrs["aria-busy"]).toBe("true");
  });

  it("in Private mode: loads nothing, says why, and Join is enabled", () => {
    const { autoLoads, html } = friendCard(false, "private", false);
    expect(autoLoads).toBe(false);
    expect(joinEnabled(html)).toBe(true);
    expect(byRole(html, "button", "Load preview")).toBeNull();
    expect(html.replaceAll("&#x27;", "'")).toContain(notice.privateMode);
  });

  it("with previews off: loads nothing, says why, and Join is enabled", () => {
    const { autoLoads, html } = friendCard(false, "off", false);
    expect(autoLoads).toBe(false);
    expect(joinEnabled(html)).toBe(true);
    expect(html.replaceAll("&#x27;", "'")).toContain(notice.previewsOff);
  });

  it("loads by itself only from a friend, only once, and only in this session", () => {
    const base = { ownsSession: true, previews: true, fromFriend: true, hasAnswer: false };
    expect(inviteCardAutoLoads({ ...base, fromFriend: false })).toBe(false);
    expect(inviteCardAutoLoads({ ...base, hasAnswer: true })).toBe(false);
    expect(inviteCardAutoLoads({ ...base, ownsSession: false })).toBe(false);
  });

  it("after an automatic look finds needsClick: shows Load preview beside an enabled Join", () => {
    const html = draw(preview("needsClick", false));
    expect(byRole(html, "button", "Load preview")).not.toBeNull();
    expect(joinEnabled(html)).toBe(true);
  });

  it("a stranger's card with previews on offers Load preview beside an enabled Join", () => {
    const html = draw(inviteCardState(true, false, null));
    expect(byRole(html, "button", "Load preview")).not.toBeNull();
    expect(joinEnabled(html)).toBe(true);
  });
});

describe("an invite the reader sent", () => {
  it("says the invitation went out, with its end, and offers no Join or history line", () => {
    const html = draw(preview("open", true), { own: true, showHistory: true });
    expect(html).toContain("Invite sent");
    expect(html).toContain("Expires");
    expect(html).not.toContain("Invited by");
    expect(byRole(html, "button", "Join Harbour Club")).toBeNull();
    expect(html).not.toContain('data-part="history"');
  });

  it("says it also before any preview, in every language's own words", () => {
    expect(draw({ kind: "notAsked" }, { own: true })).toContain("Invite sent");
    expect(draw({ kind: "notAsked" }, { own: true, locale: "tr" })).toContain(trCatalog.messageBody.invite.sent);
    expect(byRole(draw({ kind: "notAsked" }, { own: true }), "button", "Join")).toBeNull();
  });

  it("still offers Open where the reader is a member", () => {
    expect(byRole(draw(preview("alreadyMember", true), { own: true }), "button", "Open Harbour Club")).not.toBeNull();
  });
});

describe("the card's icon", () => {
  it("draws the Space icon it is given instead of initials", () => {
    const html = draw(preview("open", true), { icon: <img alt="" data-testid="space-icon" src="x.png" /> });
    expect(html).toContain('data-testid="space-icon"');
  });
});
