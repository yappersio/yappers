import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";

import type { ContactSnapshot } from "../../bridge/backend";
import type { TargetedInviteRow } from "../../bridge/scopedTargetedInvitesBridge";
import type { SpaceShortCode } from "../../bridge/shortCodesBridge";
import { I18nProvider } from "../../i18n/I18nProvider";
import type { LocalePreference } from "../../i18n/localePreference";
import { byRole, parseMarkup, textContent } from "../../test/markup";

import { InvitesSentView, type InvitesSentViewProps } from "./InvitesSent";
import type { SentInvitesState } from "./sentInvitesQuery";

const SPACE = "c".repeat(64);
const AIKO = "a".repeat(64);
const KENJI = "b".repeat(64);
const NOW = 1_700_000_000_000;
const DAY = 86_400_000;

function id(n: number): string {
  return n.toString(16).padStart(64, "0");
}

function friend(accountId: string, displayName: string): ContactSnapshot {
  return {
    accountId,
    state: "accepted",
    requestId: null,
    profile: { displayName, about: null, status: null, hasAvatar: false, photoHash: null, banner: null, revision: 1, automated: false },
    canAccept: false,
    canIgnore: false,
    canBlock: true,
  };
}

function signed(n: number, overrides: Partial<TargetedInviteRow> = {}): TargetedInviteRow {
  return {
    inviteOperationId: id(n),
    targetAccountId: AIKO,
    issuedAtMs: NOW - n * 1000,
    expiresAtMs: NOW + 6 * DAY + 1000,
    lifecycle: "available",
    acceptedOperationId: null,
    ...overrides,
  };
}

function code(value: string, invite: number): SpaceShortCode {
  return { code: value, spaceId: SPACE, inviteOperationId: id(invite), expiresAtMs: NOW + 5 * DAY + 1000, shortCode: null, shortCodeLifetime: null, shortCodeExpiresAtMs: null };
}

function ready(rows: TargetedInviteRow[], codes: SpaceShortCode[] = []): SentInvitesState {
  return { phase: "ready", rows, codes, partial: false, nextCursor: null, pending: false, errorCode: null };
}

function view(overrides: Partial<InvitesSentViewProps> = {}, language: LocalePreference = "en"): string {
  const props: InvitesSentViewProps = {
    state: ready([]),
    spaceId: SPACE,
    spaceName: "Istanbul",
    contacts: [friend(AIKO, "Aiko Tanaka"), friend(KENJI, "Kenji Sato")],
    book: {},
    delivery: {},
    nowMs: NOW,
    onRevoke: () => undefined,
    onRetry: () => undefined,
    onMore: () => undefined,
    ...overrides,
  };
  return renderToStaticMarkup(
    <I18nProvider initialPreference={language} systemLanguages={[language]}>
      <InvitesSentView {...props} />
    </I18nProvider>,
  );
}

describe("InvitesSentView: the invites you sent", () => {
  it("shows each invite's state, and Revoke only while it can still be used", () => {
    const html = view({
      state: ready([
        signed(1),
        signed(2, { targetAccountId: KENJI, lifecycle: "used", acceptedOperationId: id(9) }),
      ]),
    });
    const text = textContent(parseMarkup(html));
    expect(text).toContain("Not used yet. Works for 6 more days");
    expect(text).toContain("Used to join.");
    expect(byRole(html, "button", "Revoke the invite for Aiko Tanaka")).not.toBeNull();
    expect(byRole(html, "button", "Revoke the invite for Kenji Sato")).toBeNull();
  });

  it.each([
    ["revoked", "Revoked."],
    ["expired", "Expired."],
    ["unusable", "No longer usable."],
    ["held", "Not in effect here."],
  ] as const)("names a %s invite without offering Revoke", (lifecycle, words) => {
    const html = view({ state: ready([signed(1, { lifecycle })]) });
    expect(textContent(parseMarkup(html))).toContain(words);
    expect(byRole(html, "button", "Revoke the invite for Aiko Tanaka")).toBeNull();
  });

  it("never claims a delivery the session did not see", () => {
    const unknown = textContent(parseMarkup(view({ state: ready([signed(1)]) })));
    expect(unknown).toContain("Delivery unknown.");
    expect(unknown).not.toContain("delivered");
    const queued = view({
      state: ready([signed(1)]),
      delivery: { [id(1)]: { status: "queued", deliveryId: "delivery" } },
    });
    expect(textContent(parseMarkup(queued))).toContain("Message queued on this device.");
  });

  it("lists an old code for one person on its invite, with Copy, and the signed person", () => {
    const html = view({
      state: ready([signed(1)], [code("AAAA-1111", 1)]),
      book: { [id(1)]: { accountId: KENJI, spaceId: SPACE, expiresAtMs: NOW + 5 * DAY + 1000 } },
    });
    expect(html).toMatch(/<p(?=[^>]*data-part="code")(?=[^>]*translate="no")[^>]*>AAAA-1111<\/p>/);
    expect(byRole(html, "button", "Copy the code for Aiko Tanaka")).not.toBeNull();
    expect(byRole(html, "button", "Copy the code for Kenji Sato")).toBeNull();
  });

  it("lists an old code the read has not reached as not checked yet, by its noted person or as someone", () => {
    const noted = view({
      state: ready([], [code("BBBB-2222", 4)]),
      book: { [id(4)]: { accountId: KENJI, spaceId: SPACE, expiresAtMs: NOW + 5 * DAY + 1000 } },
    });
    expect(textContent(parseMarkup(noted))).toContain("Not checked yet.");
    expect(byRole(noted, "button", "Revoke the invite for Kenji Sato")).not.toBeNull();
    const unnoted = view({ state: ready([], [code("BBBB-2222", 4)]) });
    expect(textContent(parseMarkup(unnoted))).toContain("Someone");
    expect(byRole(unnoted, "button", "Revoke this invite")).not.toBeNull();
  });

  it("says there are none only once everything was read", () => {
    expect(textContent(parseMarkup(view()))).toContain("No invites sent for this Space yet");
    const more = view({ state: { ...ready([]), partial: true, nextCursor: "next" } });
    expect(textContent(parseMarkup(more))).not.toContain("No invites sent for this Space yet");
    expect(byRole(more, "button", "Look for more")).not.toBeNull();
    expect(textContent(parseMarkup(more))).toContain("Showing the invites read so far.");
  });

  it("offers to try again when the read failed, and shows no rows", () => {
    const html = view({
      state: { ...ready([]), phase: "error", errorCode: "scoped_network_unavailable" },
    });
    expect(byRole(html, "alert")).not.toBeNull();
    expect(byRole(html, "button", "Try again")).not.toBeNull();
    expect(html).not.toContain('data-part="item"');
  });

  it("reads in Turkish", () => {
    const html = view({ state: ready([signed(1)]) }, "tr");
    expect(textContent(parseMarkup(html))).toContain("Hen\u00fcz kullan\u0131lmad\u0131.");
    expect(byRole(html, "button", "Aiko Tanaka i\u00e7in daveti iptal et")).not.toBeNull();
  });
});
