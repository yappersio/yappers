import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";
import { I18nProvider } from "../../i18n/I18nProvider";
import { enCatalog } from "../../i18n/catalogs/en";
import { trCatalog } from "../../i18n/catalogs/tr";
import type { ScopedJoinPreview } from "../../bridge/linkPreviewBridge";
import { ScopedJoinPreviewView } from "./ScopedJoinPreviewView";
import type { JoinPreviewState } from "./scopedJoinPreview";
import { parseMarkup, textContent } from "../../test/markup";

const answer: ScopedJoinPreview = { status: "open", spaceId: "a".repeat(64), linkKind: "join",
  linkText: "hubjoin1:AAAA", hintedName: null,
  details: { spaceName: "Book club", memberCount: 12, onlineCount: null, inviterName: "Ada",
    admission: "approval", expiresAtMs: null } };
function render(preview: JoinPreviewState, locale: "en" | "tr" = "en") {
  return renderToStaticMarkup(<I18nProvider initialPreference={locale} systemLanguages={[locale]}>
    <ScopedJoinPreviewView preview={preview} onRetry={() => {}} />
  </I18nProvider>);
}
describe("join preview facts", () => {
  it.each(["en", "tr"] as const)("renders name, known counts, inviter and approval in %s without a photo fetch", (locale) => {
    const html = render({ input: "code", phase: "ready", answer }, locale);
    const text = (locale === "en" ? enCatalog : trCatalog).messageBody.invite;
    expect(html).toContain("Book club"); expect(html).toContain(text.members(12));
    expect(html).toContain("Ada"); expect(html).toContain(text.needsApproval);
    expect(html).not.toContain(text.online(0)); expect(html).not.toContain("<img");
    expect(html).not.toContain("<button");
  });
  it.each(["expired", "revoked", "notForYou", "invalid", "unreachable", "alreadyMember"] as const)(
    "shows the %s verdict without a Join action", (status) => {
      const html = render({ input: "code", phase: "ready", answer: { ...answer, status, details: null } });
      const text = enCatalog.messageBody.invite;
      expect(textContent(parseMarkup(html))).toContain(status === "alreadyMember" ? text.member : text.states[status]);
      expect(html).not.toContain(">Join<");
      expect(html.includes("<button")).toBe(status === "unreachable");
    });
  it("shows retry for a failed lookup and an honest wait while loading", () => {
    expect(render({ input: "code", phase: "failed", answer: null })).toContain(enCatalog.messageBody.invite.retry);
    const loading = render({ input: "code", phase: "loading", answer: null });
    expect(loading).toContain('aria-busy="true"'); expect(loading).toContain(enCatalog.messageBody.invite.waiting);
  });
  it("explains invite-only policy and preserves zero online as a known count", () => {
    const html = render({ input: "code", phase: "ready", answer: { ...answer,
      details: { ...answer.details!, admission: "invite_only", onlineCount: 0 } } });
    expect(html).toContain(enCatalog.scopedSpaces.joinPreviewInviteOnly);
    expect(html).toContain(enCatalog.messageBody.invite.online(0));
  });
});
