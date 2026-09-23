import { renderToStaticMarkup } from "react-dom/server";
import { MemoryRouter } from "react-router";
import { describe, expect, it } from "vitest";

import type { ScopedSpaceModeration } from "../../bridge/scopedModerationBridge";
import { I18nProvider } from "../../i18n/I18nProvider";

import { ScopedMemberPanel } from "./ScopedMemberPanel";
import type {
  ScopedSpaceMembersEntry,
  ScopedSpaceModerationEntry,
} from "./scopedSpaceQueryStore";

const SPACE_ID = "a".repeat(64);
const OWNER_ACCOUNT_ID = "b".repeat(64);
const LOCAL_ACCOUNT_ID = "c".repeat(64);
const OTHER_ACCOUNT_ID = "d".repeat(64);
const BANNED_ACCOUNT_ID = "e".repeat(64);

const readyEntry: ScopedSpaceMembersEntry = {
  kind: "members",
  status: "ready",
  requestGeneration: 1,
  errorCode: null,
  spaceId: SPACE_ID,
  members: [
    {
      accountId: OWNER_ACCOUNT_ID,
      isOwner: true,
      isLocal: false,
      membershipOperationId: "o1".padEnd(64, "0"),
    },
    {
      accountId: LOCAL_ACCOUNT_ID,
      isOwner: false,
      isLocal: true,
      membershipOperationId: "o2".padEnd(64, "0"),
    },
    {
      accountId: OTHER_ACCOUNT_ID,
      isOwner: false,
      isLocal: false,
      membershipOperationId: "o3".padEnd(64, "0"),
    },
  ],
};

/** The same Space as the owner sees it: the owner is the local account. */
const ownerViewEntry: ScopedSpaceMembersEntry = {
  ...readyEntry,
  members: readyEntry.members.map((member) => ({ ...member, isLocal: member.isOwner })),
};

const ownerStanding: ScopedSpaceModeration = {
  canKick: true,
  canBan: true,
  canUnban: true,
  canLeave: false,
  bans: [{ accountId: BANNED_ACCOUNT_ID, banOperationIds: ["f".repeat(64)] }],
};

const memberStanding: ScopedSpaceModeration = {
  canKick: false,
  canBan: false,
  canUnban: false,
  canLeave: true,
  bans: [],
};

function moderationEntry(moderation: ScopedSpaceModeration): ScopedSpaceModerationEntry {
  return {
    kind: "moderation",
    status: "ready",
    requestGeneration: 1,
    errorCode: null,
    spaceId: SPACE_ID,
    moderation,
  };
}

function render(
  isOwner: boolean,
  entry: ScopedSpaceMembersEntry | null = readyEntry,
  moderation: ScopedSpaceModerationEntry | null = null,
) {
  return renderToStaticMarkup(
    <MemoryRouter>
      <I18nProvider initialPreference="en" systemLanguages={["en"]}>
        <ScopedMemberPanel
          spaceId={SPACE_ID}
          isOwner={isOwner}
          entry={entry}
          moderationEntry={moderation}
          contacts={[]}
          onSnapshot={() => {}}
          onClose={() => {}}
        />
      </I18nProvider>
    </MemoryRouter>,
  );
}

function memberActionsLabel(accountId: string) {
  return `aria-label="Member actions for ${accountId.slice(0, 12)}"`;
}

describe("ScopedMemberPanel", () => {
  it("marks the owner and the local account among the member list", () => {
    const html = render(false);
    expect(html).toContain(OWNER_ACCOUNT_ID.slice(0, 12));
    expect(html).toContain(LOCAL_ACCOUNT_ID.slice(0, 12));
    expect(html).toContain(OTHER_ACCOUNT_ID.slice(0, 12));
    expect(html).toContain("Owner");
    expect(html).toContain("This device");
  });

  it("hides the invite-creation surface for a member who is not the owner", () => {
    const html = render(false);
    expect(html).not.toContain("Invite someone");
  });

  it("shows the invite-creation surface for the owner", () => {
    const html = render(true);
    expect(html).toContain("Invite someone");
  });

  it("shows the loading state before any members entry is cached", () => {
    const html = render(false, null);
    expect(html).toContain("Loading members");
    expect(html).not.toContain(OWNER_ACCOUNT_ID.slice(0, 12));
  });

  it("shows the empty state once a successful fetch returned no members", () => {
    const html = render(false, {
      ...readyEntry,
      members: [],
    });
    expect(html).toContain("No members yet");
  });
});

// ADR 0055 plan slice S36a: kick, ban, unban and leave.
describe("ScopedMemberPanel moderation", () => {
  it("offers no moderation control before the local account's standing is known", () => {
    const html = render(false, readyEntry, null);
    expect(html).not.toContain("Member actions for");
    expect(html).not.toContain("Leave Space");
    expect(html).not.toContain("Banned");
  });

  it("gives an account that may kick or ban a menu on every other member but the owner", () => {
    const html = render(true, ownerViewEntry, moderationEntry(ownerStanding));
    expect(html).toContain(memberActionsLabel(LOCAL_ACCOUNT_ID));
    expect(html).toContain(memberActionsLabel(OTHER_ACCOUNT_ID));
    expect(html).not.toContain(memberActionsLabel(OWNER_ACCOUNT_ID));
    // The owner never leaves its own Space.
    expect(html).not.toContain("Leave Space");
  });

  it("offers a member without kick or ban only Leave Space, on its own row", () => {
    const html = render(false, readyEntry, moderationEntry(memberStanding));
    expect(html).toContain(">Leave Space<");
    expect(html).not.toContain("Member actions for");
  });

  it("shows the Banned section with Unban only to an account that may unban", () => {
    const owner = render(true, ownerViewEntry, moderationEntry(ownerStanding));
    expect(owner).toContain(">Banned<");
    expect(owner).toContain(BANNED_ACCOUNT_ID.slice(0, 12));
    expect(owner).toContain(`aria-label="Unban ${BANNED_ACCOUNT_ID.slice(0, 12)}"`);

    const member = render(false, readyEntry, moderationEntry(memberStanding));
    expect(member).not.toContain(">Banned<");
    expect(member).not.toContain("Unban");
  });

  it("tells an unbanner when no one is banned", () => {
    const html = render(true, ownerViewEntry, moderationEntry({ ...ownerStanding, bans: [] }));
    expect(html).toContain(">Banned<");
    expect(html).toContain("No one is banned.");
  });

  it("shows the standing's own error beside the list when it could not be read", () => {
    const html = render(false, readyEntry, {
      kind: "moderation",
      status: "error",
      requestGeneration: 1,
      errorCode: "scoped_storage_unavailable",
      spaceId: SPACE_ID,
      moderation: null,
    });
    expect(html).toContain("Local storage is unavailable on this device right now.");
    expect(html).not.toContain("Leave Space");
  });
});
