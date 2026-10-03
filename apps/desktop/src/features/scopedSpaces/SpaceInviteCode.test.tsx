import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";

import type { SpaceShortCode } from "../../bridge/shortCodesBridge";
import { I18nProvider } from "../../i18n/I18nProvider";
import { enCatalog } from "../../i18n/catalogs/en";
import { trCatalog } from "../../i18n/catalogs/tr";
import type { LocalePreference } from "../../i18n/localePreference";
import { byRole, parseMarkup, textContent } from "../../test/markup";

import {
  InviteCodeView,
  SpaceInviteCode,
  pickJoinCode,
  type InviteCodeViewProps,
  type LinkState,
} from "./SpaceInviteCode";

const SPACE_ID = "a".repeat(64);
const NOW = 1_700_000_000_000;
const DAY = 86_400_000;

function code(value: string, expiresAtMs: number, inviteOperationId: string | null = null): SpaceShortCode {
  return { code: value, spaceId: SPACE_ID, inviteOperationId, expiresAtMs };
}

describe("pickJoinCode: the join-link code the invite dialog shows", () => {
  it("reuses the live join-link code that lasts longest", () => {
    const soon = code("AAAA-1111", NOW + DAY);
    const later = code("BBBB-2222", NOW + 5 * DAY);
    expect(pickJoinCode([soon, later], NOW)).toBe(later);
  });

  it("skips an invite's code and an expired one, and finds none when that is all there is", () => {
    const invite = code("CCCC-3333", NOW + 6 * DAY, "b".repeat(64));
    const expired = code("DDDD-4444", NOW - 1);
    expect(pickJoinCode([invite, expired], NOW)).toBeNull();
    expect(pickJoinCode([], NOW)).toBeNull();
  });

  it("does not take a code that ends this very moment", () => {
    expect(pickJoinCode([code("EEEE-5555", NOW)], NOW)).toBeNull();
  });
});

function view(overrides: Partial<InviteCodeViewProps> = {}, language: LocalePreference = "en"): string {
  const props: InviteCodeViewProps = {
    code: "7K2P-9QXM",
    works: "Works for 6 more days (until Oct 5).",
    uses: "Anyone with the code joins right away.",
    copyState: "idle",
    problem: null,
    linkOpen: false,
    link: { phase: "idle" },
    onCopy: () => undefined,
    onRevoke: () => undefined,
    onLinkOpenChange: () => undefined,
    onLinkRetry: () => undefined,
    ...overrides,
  };
  return renderToStaticMarkup(
    <I18nProvider initialPreference={language} systemLanguages={[language]}>
      <InviteCodeView {...props} />
    </I18nProvider>,
  );
}

describe("InviteCodeView: the code to share yourself", () => {
  it("shows the code large in the mono face, marked not for translation", () => {
    const html = view();
    expect(html).toContain('data-part="code" translate="no" class="hub-has-scope hub-scope-invite-code hub-has-part hub-part-code">7K2P-9QXM</p>');
  });

  it("says when it stops working and what it does, in plain words", () => {
    const text = textContent(parseMarkup(view()));
    expect(text).toContain("Works for 6 more days (until Oct 5).");
    expect(text).toContain("Anyone with the code joins right away.");
  });

  it("draws the code's QR, named for the code", () => {
    const html = view();
    expect(html).toContain('data-scope="qr-frame"');
    expect(html).toContain('aria-label="QR for 7K2P-9QXM"');
    expect(html).toContain("<svg");
  });

  it("offers Copy invite text and Revoke code", () => {
    const html = view();
    expect(byRole(html, "button", "Copy invite text")).not.toBeNull();
    expect(byRole(html, "button", "Revoke code")).not.toBeNull();
  });

  it("keeps the long link behind a collapsed Show full link", () => {
    const html = view();
    const toggle = byRole(html, "button", "Show full link");
    expect(toggle?.attrs["aria-expanded"]).toBe("false");
    expect(html).not.toContain("hubjoin1:");
  });

  it("opens the link in a copy field once it is made, and says when it is being made", () => {
    const made: LinkState = { phase: "ready", text: "hubjoin1:ABCDEF" };
    const open = view({ linkOpen: true, link: made });
    expect(byRole(open, "button", "Hide full link")?.attrs["aria-expanded"]).toBe("true");
    expect(open).toContain("hubjoin1:ABCDEF");
    const making = view({ linkOpen: true, link: { phase: "loading" } });
    expect(making).toContain("Making the link");
  });

  it("says the link could not be made, and offers to try again", () => {
    const html = view({ linkOpen: true, link: { phase: "failed", errorCode: "scoped_network_unavailable" } });
    const alert = byRole(html, "alert");
    expect(alert === null ? null : textContent(alert)).toBe("The network is unavailable right now.");
    expect(byRole(html, "button", "Try again")).not.toBeNull();
  });

  it("shows what went wrong with a copy in the message line", () => {
    expect(textContent(parseMarkup(view({ problem: "Couldn't copy to the clipboard." })))).toContain(
      "Couldn't copy to the clipboard.",
    );
    expect(byRole(view({ problem: "x" }), "status")).not.toBeNull();
  });

  it("reads in Turkish", () => {
    const html = view({ works: "6 g\u00fcn daha ge\u00e7erli (biti\u015f: 5 Eki)." }, "tr");
    expect(byRole(html, "button", "Davet metnini kopyala")).not.toBeNull();
    expect(byRole(html, "button", "Kodu iptal et")).not.toBeNull();
    expect(byRole(html, "button", "Tam ba\u011flant\u0131y\u0131 g\u00f6ster")).not.toBeNull();
    expect(html).toContain('aria-label="7K2P-9QXM i\u00e7in QR"');
  });
});

describe("SpaceInviteCode", () => {
  it("names what it is preparing while the code is being read or made", () => {
    const html = renderToStaticMarkup(
      <I18nProvider initialPreference="en" systemLanguages={["en"]}>
        <SpaceInviteCode spaceId={SPACE_ID} policy="open" />
      </I18nProvider>,
    );
    expect(byRole(html, "status", "Making an invite code\u2026")).not.toBeNull();
  });
});

describe("the code's words follow the join policy (T69)", () => {
  it("lets an open Space's holder in, and an approval Space's holder ask", () => {
    for (const catalog of [enCatalog, trCatalog]) {
      expect(catalog.inviteFlow.share.uses("open")).not.toBe(catalog.inviteFlow.share.uses("approval"));
    }
    expect(enCatalog.inviteFlow.share.uses("open")).toBe("Anyone with the code joins right away.");
    expect(enCatalog.inviteFlow.share.uses("approval")).toBe("Anyone with the code can ask to join.");
  });
});
