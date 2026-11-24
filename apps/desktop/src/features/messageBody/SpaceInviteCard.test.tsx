import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it, vi } from "vitest";

import type { ScopedJoinPreviewStatus } from "../../bridge/linkPreviewBridge";
import { enCatalog } from "../../i18n/catalogs/en";
import { trCatalog } from "../../i18n/catalogs/tr";
import { I18nProvider } from "../../i18n/I18nProvider";
import { byRole, parseMarkup, textContent, type MarkupNode } from "../../test/markup";

import { inviteCardFacts, type InviteCardState } from "./inviteCardModel";
import { InviteCardView, inviteCardLines } from "./SpaceInviteCard";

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
    expect(notAsked.action).toBe("load");
    expect(inviteCardLines(notAsked, "invite", text, NOW, "en-US").lines).toEqual([
      text.loadHint,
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

  it("shows Join that cannot be pressed, and busy, while waiting", () => {
    const html = draw({ kind: "waiting" });
    expect(card(html).attrs["aria-busy"]).toBe("true");
    const [button] = buttons(html);
    expect(button?.attrs["aria-disabled"]).toBe("true");
    expect(textContent(button!)).toBe("Join");
  });

  it("marks the button busy while a look for a press is under way", () => {
    const html = draw(preview("open", true), { busy: true });
    expect(card(html).attrs["aria-busy"]).toBe("true");
    expect(byRole(html, "button", "Join Harbour Club")?.attrs["aria-busy"]).toBe("true");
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

  it("offers Try again where nobody answered, and where the lookup failed", () => {
    for (const state of [preview("unreachable", false), { kind: "failed" } as InviteCardState]) {
      const html = draw(state);
      expect(textContent(buttons(html)[0]!)).toBe("Try again");
      expect(textContent(parts(html, "status")[0]!)).toBe("Unreachable");
    }
  });

  it("asks nothing when the card appears, and offers Load preview instead", () => {
    const html = draw({ kind: "notAsked" });
    expect(textContent(buttons(html)[0]!)).toBe("Load preview");
    expect(textContent(parts(html, "detail")[0]!)).toBe(text.loadHint);
    expect(card(html).attrs["data-tone"]).toBe("plain");
  });

  it("offers Load preview for a link it would not dial unasked, and says why", () => {
    const html = draw(preview("needsClick", false));
    expect(textContent(buttons(html)[0]!)).toBe("Load preview");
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
