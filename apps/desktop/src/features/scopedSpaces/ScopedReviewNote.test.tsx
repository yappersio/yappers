import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";

import type { ScopedMessage, ScopedMessageReview } from "../../bridge/scopedMessageDto";
import type { ScopedPermission } from "../../bridge/scopedRolesBridge";
import type { ScopedSpaceSummary } from "../../bridge/scopedSpacesBridge";
import { I18nProvider } from "../../i18n/I18nProvider";
import { byRole, countRole } from "../../test/markup";
import {
  ScopedReviewNote,
  ScopedReviewNoteView,
  scopedCanModerate,
  type ReviewNoteViewProps,
} from "./ScopedReviewNote";
import { SCOPED_SPACE_LIST_KEY } from "./scopedSpaceQueryRuntime";
import type { ScopedSpaceQueryState } from "./scopedSpaceQueryStore";

type Locale = "en" | "tr";

const DAY = 86_400_000;
const HOUR = 3_600_000;
const NOW = 1_800_000_000_000;
const SPACE = "s".repeat(64);
const OTHER_SPACE = "t".repeat(64);
const CHANNEL = "c".repeat(64);
const ME = "a".repeat(64);
const THEM = "b".repeat(64);

const REVIEW: ScopedMessageReview = {
  revisionOperationId: "r".repeat(64),
  entries: ["casino", "salak*"],
  expiresAtMs: NOW + 6 * DAY + 2 * HOUR,
};

function render(props: Partial<ReviewNoteViewProps> = {}, locale: Locale = "en"): string {
  const all: ReviewNoteViewProps = {
    review: REVIEW,
    now: NOW,
    own: false,
    canModerate: true,
    canDelete: true,
    approving: false,
    onApprove: () => undefined,
    onDelete: () => undefined,
    ...props,
  };
  return renderToStaticMarkup(
    <I18nProvider initialPreference={locale} systemLanguages={[locale]}>
      <ScopedReviewNoteView {...all} />
    </I18nProvider>,
  );
}

describe("the note a held message wears", () => {
  it("tells the author it waits, for how long, why, and who can see it", () => {
    const html = render({ own: true, canModerate: false, canDelete: true });
    expect(html).toContain('data-role="author"');
    expect(html).toContain("Waiting for review");
    expect(html).toContain("6 days left");
    expect(html).toContain("Only you and moderators can see it until one approves it.");
    expect(html).toContain("Matched: casino, salak*");
    // An author who cannot moderate only reads: Approve is a moderator's.
    expect(countRole(html, "button")).toBe(0);
  });

  it("tells a moderator the same about someone else's message, with Approve and Delete", () => {
    const html = render();
    expect(html).toContain('data-role="moderator"');
    expect(html).toContain("Only its author and moderators can see it until one approves it.");
    expect(html).toContain("Matched: casino, salak*");
    expect(byRole(html, "button", "Approve")?.attrs["data-variant"]).toBe("primary");
    expect(byRole(html, "button", "Delete")?.attrs["data-variant"]).toBe("secondary");
  });

  it("gives a moderator who wrote the message both the author's words and the buttons", () => {
    const html = render({ own: true });
    expect(html).toContain("Only you and moderators can see it until one approves it.");
    expect(byRole(html, "button", "Approve")).not.toBeNull();
    expect(byRole(html, "button", "Delete")).not.toBeNull();
  });

  it("leaves Delete out for a moderator who may not delete other people's messages", () => {
    const html = render({ canDelete: false });
    expect(byRole(html, "button", "Approve")).not.toBeNull();
    expect(byRole(html, "button", "Delete")).toBeNull();
  });

  it("looks busy while the approval is out, and holds both buttons still", () => {
    const html = render({ approving: true });
    expect(byRole(html, "button", "Approve")?.attrs["aria-busy"]).toBe("true");
    expect(byRole(html, "button", "Approve")?.attrs["aria-disabled"]).toBe("true");
    expect(byRole(html, "button", "Delete")?.attrs["aria-disabled"]).toBe("true");
    expect(byRole(render(), "button", "Approve")?.attrs["aria-busy"]).toBeUndefined();
  });

  it("counts the time left down to the minute, and names it expired at the end", () => {
    expect(render({ now: NOW + 6 * DAY })).toContain("2 hours left");
    expect(render({ now: NOW + 6 * DAY + 2 * HOUR - 90_000 })).toContain("1 minute left");
    expect(render({ now: NOW + 6 * DAY + 2 * HOUR - 5_000 })).toContain("Less than a minute left");
    expect(render({ now: NOW + 7 * DAY })).toContain("Expired");
  });

  it("speaks Turkish, with none of the English left", () => {
    const html = render({ own: true }, "tr");
    expect(html).toContain("\u0130ncelemede bekliyor");
    expect(html).toContain("6 g\u00fcn kald\u0131");
    expect(html).toContain("Bir denet\u00e7i onaylayana kadar yaln\u0131zca sen ve denet\u00e7iler g\u00f6rebilir.");
    expect(html).toContain("E\u015fle\u015fen: casino, salak*");
    expect(byRole(html, "button", "Onayla")).not.toBeNull();
    expect(byRole(html, "button", "Sil")).not.toBeNull();
    expect(html).not.toContain("Waiting for review");
    expect(html).not.toContain("Approve");
  });
});

function space(permissions: ScopedPermission[], overrides: Partial<ScopedSpaceSummary> = {}): ScopedSpaceSummary {
  return {
    spaceId: SPACE,
    name: "Atlas",
    ownerAccountId: THEM,
    isOwner: false,
    isMember: true,
    permissions,
    isAdmin: false,
    channelCount: 1,
    avatar: null,
    archived: false,
    updateRequired: false,
    ...overrides,
  };
}

function stateWith(
  spaces: ScopedSpaceSummary[] | null,
  accountId: string | null = ME,
): Pick<ScopedSpaceQueryState, "accountId" | "entries"> {
  return {
    accountId,
    entries:
      spaces === null
        ? {}
        : {
            [SCOPED_SPACE_LIST_KEY]: {
              kind: "spaceList",
              status: "ready",
              spaces,
              syncing: [],
              requestGeneration: 1,
              errorCode: null,
            },
          },
  };
}

describe("who may moderate, from the Space list this device holds", () => {
  it("is true for a member holding moderate_messages", () => {
    expect(scopedCanModerate(stateWith([space(["moderate_messages"])]), ME, SPACE)).toBe(true);
  });

  it("is true for the owner and an Admin, whom the backend lists with every permission", () => {
    const everything: ScopedPermission[] = [
      "manage_space",
      "manage_channels",
      "manage_roles",
      "invite",
      "moderate_messages",
    ];
    expect(scopedCanModerate(stateWith([space(everything, { isOwner: true })]), ME, SPACE)).toBe(true);
    expect(scopedCanModerate(stateWith([space(everything, { isAdmin: true })]), ME, SPACE)).toBe(true);
  });

  it("is false for a member without it, however much else they may do", () => {
    expect(scopedCanModerate(stateWith([space([])]), ME, SPACE)).toBe(false);
    expect(scopedCanModerate(stateWith([space(["manage_channels", "invite"])]), ME, SPACE)).toBe(false);
  });

  it("is false while the Space list is not held, or holds another Space", () => {
    expect(scopedCanModerate(stateWith(null), ME, SPACE)).toBe(false);
    expect(scopedCanModerate(stateWith([space(["moderate_messages"])]), ME, OTHER_SPACE)).toBe(false);
    expect(scopedCanModerate(stateWith([]), ME, SPACE)).toBe(false);
  });

  it("is false for an account other than the one the list was read for", () => {
    expect(scopedCanModerate(stateWith([space(["moderate_messages"])], THEM), ME, SPACE)).toBe(false);
    expect(scopedCanModerate(stateWith([space(["moderate_messages"])], null), ME, SPACE)).toBe(false);
  });
});

function message(authorAccountId: string): ScopedMessage {
  return {
    messageId: "m".repeat(64),
    createOperationId: "o".repeat(64),
    authorAccountId,
    authorDeviceId: "d".repeat(64),
    createdAtMs: NOW - 1_000,
    edited: false,
    content: { kind: "available", text: "buy casino now", attachments: [] },
    delivery: null,
    reactions: [],
    pinned: false,
    blockedAuthor: false,
    replyTo: null,
    review: REVIEW,
  };
}

function renderWired(authorAccountId: string, canDeleteOthers = false): string {
  return renderToStaticMarkup(
    <I18nProvider initialPreference="en" systemLanguages={["en"]}>
      <ScopedReviewNote
        spaceId={SPACE}
        channelId={CHANNEL}
        message={message(authorAccountId)}
        review={REVIEW}
        localAccountId={ME}
        canDeleteOthers={canDeleteOthers}
        onDelete={() => undefined}
      />
    </I18nProvider>,
  );
}

describe("the note on a timeline row", () => {
  it("is the author's when the local account wrote the message, a moderator's when someone else did", () => {
    expect(renderWired(ME)).toContain('data-role="author"');
    expect(renderWired(THEM)).toContain('data-role="moderator"');
  });

  it("offers no button until the Space list says the local account moderates", () => {
    // A server render sees an empty store: nobody moderates yet, so the note only reads.
    expect(countRole(renderWired(THEM, true), "button")).toBe(0);
    expect(countRole(renderWired(ME), "button")).toBe(0);
  });
});
