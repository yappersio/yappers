import { renderToStaticMarkup } from "react-dom/server";
import { MemoryRouter } from "react-router";
import { describe, expect, it } from "vitest";

import { I18nProvider } from "../../i18n/I18nProvider";

import { ScopedMemberPanel } from "./ScopedMemberPanel";
import type { ScopedSpaceMembersEntry } from "./scopedSpaceQueryStore";

const SPACE_ID = "a".repeat(64);
const OWNER_ACCOUNT_ID = "b".repeat(64);
const LOCAL_ACCOUNT_ID = "c".repeat(64);
const OTHER_ACCOUNT_ID = "d".repeat(64);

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

function render(isOwner: boolean, entry: ScopedSpaceMembersEntry | null = readyEntry) {
  return renderToStaticMarkup(
    <MemoryRouter>
      <I18nProvider initialPreference="en" systemLanguages={["en"]}>
        <ScopedMemberPanel
          spaceId={SPACE_ID}
          isOwner={isOwner}
          entry={entry}
          contacts={[]}
          onSnapshot={() => {}}
          onClose={() => {}}
        />
      </I18nProvider>
    </MemoryRouter>,
  );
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
