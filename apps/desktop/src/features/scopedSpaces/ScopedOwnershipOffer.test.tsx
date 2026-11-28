import { renderToStaticMarkup } from "react-dom/server";
import { afterEach, describe, expect, it } from "vitest";

import type { ScopedOwnershipOffer } from "../../bridge/scopedRolesBridge";
import type { ScopedSpaceMember } from "../../bridge/scopedSpacesBridge";
import { I18nProvider } from "../../i18n/I18nProvider";
import { enCatalog } from "../../i18n/catalogs/en";
import { byRole, parseMarkup, textContent } from "../../test/markup";

import {
  OFFER_DIALOG_START,
  offerDialogReady,
  offerDialogReducer,
  scopedOfferErrorMessage,
  scopedOfferExpected,
  scopedOfferNameMatches,
  scopedOfferStillPossible,
  type OfferDialogState,
} from "./ScopedOwnershipOffer";
import { ScopedSpaceMembersSection } from "./ScopedSpaceMembersSettings";
import { SCOPED_SPACE_LIST_KEY, scopedMembersKey } from "./scopedSpaceQueryRuntime";
import {
  scopedSpaceQueryStore,
  type ScopedSpaceMembersEntry,
  type ScopedSpaceRolesEntry,
} from "./scopedSpaceQueryStore";
import { resetScopedMemberPaging, setScopedMemberPaging } from "./scopedMemberPaging";

const SPACE_ID = "a".repeat(64);
const LOCAL = "c".repeat(64);
const MERT = "d".repeat(64);
const LENA = "e".repeat(64);
const OFFER_ID = "f".repeat(64);
const TEXT = enCatalog.scopedSpaces;

function member(accountId: string, overrides: Partial<ScopedSpaceMember> = {}): ScopedSpaceMember {
  return {
    accountId,
    isOwner: false,
    isLocal: false,
    displayName: null,
    membershipOperationId: `op-${accountId.slice(0, 4)}`,
    isAdmin: false,
    roleIds: [],
    hasAvatar: false,
    photoHash: null,
    profileRevision: null,
    automated: false,
    ...overrides,
  };
}

const MEMBERS = [
  member(LOCAL, { isOwner: true, isLocal: true, displayName: "Deniz" }),
  member(MERT, { displayName: "Mert" }),
  member(LENA, { displayName: "Lena" }),
];

function membersEntry(members: ScopedSpaceMember[]): ScopedSpaceMembersEntry {
  return {
    kind: "members",
    spaceId: SPACE_ID,
    status: "ready",
    requestGeneration: 1,
    errorCode: null,
    members,
  };
}

function rolesEntry(offers: ScopedOwnershipOffer[]): ScopedSpaceRolesEntry {
  return {
    kind: "roles",
    spaceId: SPACE_ID,
    status: "ready",
    requestGeneration: 1,
    errorCode: null,
    roles: [],
    offers,
  };
}

describe("the typed name", () => {
  it("asks for the Space's name, or the heir's when the Space's name is blank", () => {
    expect(scopedOfferExpected("  Tokyo   Crew ", "Mert")).toEqual({ expected: "Tokyo Crew", kind: "space" });
    expect(scopedOfferExpected("   ", "Mert  Kaya")).toEqual({ expected: "Mert Kaya", kind: "owner" });
  });

  it("is exact and case-sensitive, with no case folding", () => {
    expect(scopedOfferNameMatches("Tokyo Crew", "Tokyo Crew")).toBe(true);
    expect(scopedOfferNameMatches("tokyo crew", "Tokyo Crew")).toBe(false);
    expect(scopedOfferNameMatches("TOKYO CREW", "Tokyo Crew")).toBe(false);
  });

  it("keeps a Turkish dotted and dotless i apart", () => {
    expect(scopedOfferNameMatches("Istanbul", "\u0130stanbul")).toBe(false);
    expect(scopedOfferNameMatches("\u0131stanbul", "Istanbul")).toBe(false);
    expect(scopedOfferNameMatches("\u0130stanbul", "\u0130stanbul")).toBe(true);
  });

  it("ignores spaces around the name and doubled inside it, and compares NFC", () => {
    expect(scopedOfferNameMatches("Tokyo Crew  ", "Tokyo Crew")).toBe(true);
    expect(scopedOfferNameMatches("  Tokyo    Crew", "Tokyo Crew")).toBe(true);
    expect(scopedOfferNameMatches("Tokyo Crew", "Tokyo  Crew")).toBe(true);
    expect(scopedOfferNameMatches("TokyoCrew", "Tokyo Crew")).toBe(false);
    expect(scopedOfferNameMatches("Cafe\u0301", "Caf\u00e9")).toBe(true);
  });

  it("never matches an empty name", () => {
    expect(scopedOfferNameMatches("", "")).toBe(false);
    expect(scopedOfferNameMatches("  ", " ")).toBe(false);
  });
});

describe("offerDialogReducer", () => {
  const typed = (state: OfferDialogState, value: string) =>
    offerDialogReducer(state, { kind: "type", value });

  it("explains first, and asks for the name only after Continue", () => {
    expect(OFFER_DIALOG_START.step).toBe("explain");
    expect(offerDialogReady(typed(OFFER_DIALOG_START, "Tokyo Crew"), "Tokyo Crew")).toBe(false);
    const confirm = offerDialogReducer(OFFER_DIALOG_START, { kind: "continue" });
    expect(confirm.step).toBe("confirm");
    expect(offerDialogReady(confirm, "Tokyo Crew")).toBe(false);
    expect(offerDialogReady(typed(confirm, "Tokyo Cre"), "Tokyo Crew")).toBe(false);
    expect(offerDialogReady(typed(confirm, "Tokyo Crew "), "Tokyo Crew")).toBe(true);
  });

  it("runs once, and a refusal returns the button with its message until the next keystroke", () => {
    const ready = typed(offerDialogReducer(OFFER_DIALOG_START, { kind: "continue" }), "Tokyo Crew");
    const busy = offerDialogReducer(ready, { kind: "submit" });
    expect(busy.busy).toBe(true);
    expect(offerDialogReady(busy, "Tokyo Crew")).toBe(false);
    expect(offerDialogReducer(busy, { kind: "submit" })).toBe(busy);
    expect(typed(busy, "x")).toBe(busy);
    const refused = offerDialogReducer(busy, { kind: "failed", message: "Mert left." });
    expect(refused).toMatchObject({ busy: false, failure: "Mert left." });
    expect(offerDialogReady(refused, "Tokyo Crew")).toBe(true);
    expect(typed(refused, "Tokyo Crew").failure).toBeNull();
    expect(offerDialogReducer(busy, { kind: "done" }).busy).toBe(false);
  });
});

describe("scopedOfferErrorMessage", () => {
  it("maps the Space's refusals, a member who left, and everything else", () => {
    expect(scopedOfferErrorMessage("scoped_ownership_offer_not_owner", "Mert", TEXT)).toBe(
      "Only the owner can offer this Space, and only to another member.",
    );
    expect(scopedOfferErrorMessage("scoped_ownership_offer_self", "Mert", TEXT)).toBe(
      "You cannot offer the Space to yourself.",
    );
    expect(scopedOfferErrorMessage("scoped_ownership_offer_closed", "Mert", TEXT)).toBe(
      "Ownership of this Space changed meanwhile.",
    );
    expect(scopedOfferErrorMessage("scoped_not_member", "Mert", TEXT)).toBe(
      "Mert is no longer a member of this Space.",
    );
    expect(scopedOfferErrorMessage("scoped_network_unavailable", "Mert", TEXT)).toBe(
      TEXT.errorMessage("scoped_network_unavailable"),
    );
  });
});

describe("scopedOfferStillPossible", () => {
  afterEach(() => {
    scopedSpaceQueryStore.getState().reset();
    resetScopedMemberPaging();
  });

  function seed(isOwner: boolean, members: ScopedSpaceMember[], complete = true) {
    setScopedMemberPaging(SPACE_ID, { next: complete ? null : LENA, total: 900, bots: 0 });
    scopedSpaceQueryStore.getState().replace(SCOPED_SPACE_LIST_KEY, {
      kind: "spaceList",
      status: "ready",
      requestGeneration: 1,
      errorCode: null,
      spaces: [
        {
          spaceId: SPACE_ID,
          name: "Tokyo Crew",
          ownerAccountId: isOwner ? LOCAL : MERT,
          isOwner,
          isMember: true,
          permissions: [],
          isAdmin: !isOwner,
          channelCount: 1,
          avatar: null,
          archived: false,
          updateRequired: false,
        },
      ],
      syncing: [],
    });
    scopedSpaceQueryStore.getState().replace(scopedMembersKey(SPACE_ID), membersEntry(members));
  }

  it("holds while the reader owns the Space and the member is still another member", () => {
    seed(true, MEMBERS);
    expect(scopedOfferStillPossible(SPACE_ID, MERT)).toBe(true);
    expect(scopedOfferStillPossible(SPACE_ID, LOCAL)).toBe(false);
  });

  it("fails once the reader no longer owns it or the member left", () => {
    seed(false, MEMBERS);
    expect(scopedOfferStillPossible(SPACE_ID, MERT)).toBe(false);
    seed(true, MEMBERS.filter((entry) => entry.accountId !== MERT));
    expect(scopedOfferStillPossible(SPACE_ID, MERT)).toBe(false);
  });

  it("holds for a searched member beyond the loaded pages, which the backend checks (R5-C-01)", () => {
    seed(true, MEMBERS.filter((entry) => entry.accountId !== MERT), false);
    expect(scopedOfferStillPossible(SPACE_ID, MERT)).toBe(true);
    seed(false, MEMBERS.filter((entry) => entry.accountId !== MERT), false);
    expect(scopedOfferStillPossible(SPACE_ID, MERT)).toBe(false);
  });
});

describe("ScopedSpaceMembersSection", () => {
  function render(
    isOwner: boolean,
    members: ScopedSpaceMember[],
    locale: "en" | "tr" = "en",
    offers: ScopedOwnershipOffer[] = [],
  ) {
    return renderToStaticMarkup(
      <I18nProvider initialPreference={locale} systemLanguages={[locale]}>
        <ScopedSpaceMembersSection
          spaceId={SPACE_ID}
          spaceName="Tokyo Crew"
          ownerAccountId={isOwner ? LOCAL : MERT}
          isOwner={isOwner}
          permissions={["view_channel", "manage_roles"]}
          membersEntry={membersEntry(members)}
          rolesEntry={rolesEntry(offers)}
        />
      </I18nProvider>,
    );
  }

  it("shows the owner and the searchable member list, without a bare offer picker", () => {
    const html = render(true, MEMBERS);
    expect(textContent(parseMarkup(html))).toContain("Owner");
    expect(byRole(html, "searchbox")).not.toBeNull();
    expect(textContent(parseMarkup(html))).toContain("Mert");
    expect(byRole(html, "combobox", "New owner")).toBeNull();
    expect(byRole(html, "button", "Offer ownership…")).toBeNull();
  });

  it("says (you) on the Owner line when the reader owns the Space, and lets it take focus", () => {
    const html = render(true, MEMBERS);
    const owner = parseMarkup(html);
    expect(textContent(owner)).toContain("Deniz(you)");
    expect(html).toContain('tabindex="-1" data-scope="space-ownership" data-part="owner"');
  });

  it("shows the open offer with its Withdraw action to the owner who made it", () => {
    const html = render(true, MEMBERS, "en", [
      { offerId: OFFER_ID, heirAccountId: MERT, mine: false, byMe: true },
    ]);
    expect(textContent(parseMarkup(html))).toContain(
      "Offered to Mert: waiting for them to accept",
    );
    expect(byRole(html, "button", "Withdraw")).not.toBeNull();
  });

  it("offers no bare offer input to anyone but the owner", () => {
    const html = render(false, [
      member(MERT, { isOwner: true, displayName: "Mert" }),
      member(LOCAL, { isLocal: true, isAdmin: true }),
    ]);
    expect(textContent(parseMarkup(html))).toContain("Mert");
    expect(byRole(html, "combobox", "New owner")).toBeNull();
    expect(byRole(html, "searchbox")).not.toBeNull();
  });

  it("says so when there is nobody to offer the Space to", () => {
    const html = render(true, [MEMBERS[0] as ScopedSpaceMember]);
    expect(textContent(parseMarkup(html))).toContain("There is nobody else in this Space to offer it to.");
    expect(byRole(html, "combobox", "New owner")).toBeNull();
  });

  it("speaks Turkish", () => {
    const html = render(true, MEMBERS, "tr");
    expect(byRole(html, "searchbox")).not.toBeNull();
  });
});
