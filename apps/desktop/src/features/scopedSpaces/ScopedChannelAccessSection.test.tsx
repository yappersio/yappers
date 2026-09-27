import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";

import type { ScopedChannelAccessGrant } from "../../bridge/scopedChannelAccessBridge";
import type { ScopedRoleSummary } from "../../bridge/scopedRolesBridge";
import type { ScopedSpaceMember } from "../../bridge/scopedSpacesBridge";
import { I18nProvider } from "../../i18n/I18nProvider";

import { ScopedChannelAccessRevokeDialog } from "./ScopedChannelAccessRevokeDialog";
import { ScopedChannelAccessSection } from "./ScopedChannelAccessSection";
import { ScopedChannelSettingsPanel } from "./ScopedChannelSettingsPanel";
import type { ScopedChannelAccessEntry, ScopedQueryEntry } from "./scopedSpaceQueryStore";

const SPACE_ID = "a".repeat(64);
const CHANNEL_ID = "b".repeat(64);

const LOCAL: ScopedSpaceMember = {
  accountId: "1".repeat(64),
  isOwner: true,
  isLocal: true,
  displayName: null,
  membershipOperationId: "1".repeat(64),
  isAdmin: false,
  roleIds: [],
};
const ALICE: ScopedSpaceMember = {
  accountId: "2".repeat(64),
  isOwner: false,
  isLocal: false,
  displayName: null,
  membershipOperationId: "3".repeat(64),
  isAdmin: false,
  roleIds: [],
};
const BOB: ScopedSpaceMember = { ...ALICE, accountId: "4".repeat(64) };
const MEMBERS = [LOCAL, ALICE, BOB];

const WRITERS: ScopedRoleSummary = {
  roleId: "5".repeat(64),
  name: "Writers",
  permissions: [],
  memberCount: 1,
};
const READERS: ScopedRoleSummary = { ...WRITERS, roleId: "6".repeat(64), name: "Readers" };
const ROLES = [WRITERS, READERS];

const FOUNDING: ScopedChannelAccessGrant = {
  grantId: "7".repeat(64),
  grantee: {
    kind: "member",
    accountId: LOCAL.accountId,
    membershipOperationId: LOCAL.membershipOperationId,
  },
  mode: "read_write",
};
const WRITERS_GRANT: ScopedChannelAccessGrant = {
  grantId: "8".repeat(64),
  grantee: { kind: "role", roleId: WRITERS.roleId },
  mode: "read_write",
};
const ALICE_GRANT: ScopedChannelAccessGrant = {
  grantId: "9".repeat(64),
  grantee: {
    kind: "member",
    accountId: ALICE.accountId,
    membershipOperationId: ALICE.membershipOperationId,
  },
  mode: "read_only",
};
const EVERYONE_GRANT: ScopedChannelAccessGrant = {
  grantId: "c".repeat(64),
  grantee: { kind: "everyone" },
  mode: "read_only",
};

function accessEntry(
  grants: ScopedChannelAccessGrant[],
  overrides: Partial<ScopedChannelAccessEntry> = {},
): ScopedChannelAccessEntry {
  return {
    kind: "channelAccess",
    spaceId: SPACE_ID,
    channelId: CHANNEL_ID,
    status: "ready",
    grants,
    requestGeneration: 1,
    errorCode: null,
    ...overrides,
  };
}

function render(entry: ScopedQueryEntry | null) {
  return renderToStaticMarkup(
    <I18nProvider initialPreference="en" systemLanguages={["en"]}>
      <ScopedChannelAccessSection
        spaceId={SPACE_ID}
        channelId={CHANNEL_ID}
        entry={entry}
        members={MEMBERS}
        roles={ROLES}
      />
    </I18nProvider>,
  );
}

/** The markup of the add form's grantee picker. */
function granteePicker(html: string): string {
  const picker = html.split("Choose who")[1]?.split("</select>")[0];
  if (picker === undefined) throw new Error("no grantee picker");
  return picker;
}

describe("ScopedChannelAccessSection", () => {
  it("lists every live grant -- everyone, then roles, then members -- with its mode", () => {
    const html = render(accessEntry([ALICE_GRANT, FOUNDING, WRITERS_GRANT, EVERYONE_GRANT]));
    expect(html).toContain(">Access<");
    const everyone = html.indexOf(">Everyone<");
    const writers = html.indexOf(">Writers<");
    const alice = html.indexOf(`>${"2".repeat(12)}<`);
    const local = html.indexOf(`>${"1".repeat(12)} (you)<`);
    expect(everyone).toBeGreaterThan(-1);
    expect(writers).toBeGreaterThan(everyone);
    expect(alice).toBeGreaterThan(writers);
    expect(local).toBeGreaterThan(writers);
    expect(html).toContain('data-mode="read_only">Read only<');
    expect(html).toContain('data-mode="read_write">Read and write<');
    expect(html).toContain("Every member can read this channel.");
    expect(html).toContain("To change a permission, remove the grant and add it again.");
  });

  it("offers Remove on each grant, naming its grantee, with no confirmation open yet", () => {
    const html = render(accessEntry([FOUNDING, WRITERS_GRANT]));
    expect(html).toContain('aria-label="Remove access for Writers"');
    expect(html).toContain(`aria-label="Remove access for ${"1".repeat(12)} (you)"`);
    expect(html).not.toContain("Remove access for Writers?");
  });

  it("says a channel with no grant to everyone is private", () => {
    const html = render(accessEntry([FOUNDING, WRITERS_GRANT]));
    expect(html).toContain("Private: only these grants, the owner and Admins can read this channel.");
    expect(html).not.toContain("Every member can read this channel.");
  });

  it("adds access for everyone, a role or a member no live grant names yet, in either mode", () => {
    const html = render(accessEntry([FOUNDING, WRITERS_GRANT, ALICE_GRANT]));
    expect(html).toContain("Add access");
    expect(html).toContain("Member or role");
    const picker = granteePicker(html);
    expect(picker).toContain(">Everyone<");
    expect(picker).toContain(">Readers<");
    expect(picker).toContain(`>${"4".repeat(12)}<`);
    // Already granted, or the owner, who reads every channel.
    expect(picker).not.toContain(">Writers<");
    expect(picker).not.toContain(`>${"2".repeat(12)}<`);
    expect(picker).not.toContain(`>${"1".repeat(12)}`);
    expect(html).toContain("Permission");
    expect(html).toContain('<option value="read_write" selected="">Read and write</option>');
    expect(html).toContain('<option value="read_only">Read only</option>');
    expect(html).toContain(">Add<");
    // The history choice (ADR 0055 plan slice S35d, owner decision 55):
    // shown while no grantee is picked yet, checked by default -- the
    // Space's own history policy is read once the form mounts, and this
    // static render only ever reaches the state before that read settles
    // (see `ScopedHistoryPolicyControls.test.tsx`'s own note on this
    // project's vitest tier having no jsdom/effect execution).
    expect(html).toContain("Can see earlier messages");
    expect(html).toContain('checked=""');
  });

  it("says when everyone who could be added already has access", () => {
    const bobGrant: ScopedChannelAccessGrant = {
      grantId: "d".repeat(64),
      grantee: {
        kind: "member",
        accountId: BOB.accountId,
        membershipOperationId: BOB.membershipOperationId,
      },
      mode: "read_write",
    };
    const readersGrant: ScopedChannelAccessGrant = {
      grantId: "e".repeat(64),
      grantee: { kind: "role", roleId: READERS.roleId },
      mode: "read_only",
    };
    const html = render(
      accessEntry([FOUNDING, WRITERS_GRANT, ALICE_GRANT, EVERYONE_GRANT, bobGrant, readersGrant]),
    );
    expect(html).toContain("Everyone who could be added already has access.");
    expect(html).not.toContain("Choose who");
  });

  it("shows loading, then a typed refusal with Retry, and keeps the list through a failed refresh", () => {
    expect(render(null)).toContain("Loading access");

    const failed = render(
      accessEntry([], { status: "error", errorCode: "scoped_no_channel_access" }),
    );
    expect(failed).toContain("You do not have access to this channel.");
    expect(failed).toContain(">Retry<");
    expect(failed).not.toContain("Add access");

    const degraded = render(
      accessEntry([FOUNDING], { status: "error", errorCode: "scoped_rejected" }),
    );
    expect(degraded).toContain("The Space rejected this action.");
    expect(degraded).toContain(`>${"1".repeat(12)} (you)<`);
  });
});

describe("ScopedChannelAccessRevokeDialog", () => {
  it("names the grantee a revocation would end, with Cancel beside the confirmation", () => {
    const html = renderToStaticMarkup(
      <I18nProvider initialPreference="en" systemLanguages={["en"]}>
        <ScopedChannelAccessRevokeDialog
          spaceId={SPACE_ID}
          channelId={CHANNEL_ID}
          target={{ grantId: WRITERS_GRANT.grantId, name: "Writers" }}
          onClose={() => {}}
        />
      </I18nProvider>,
    );
    expect(html).toContain("Remove access for Writers?");
    expect(html).toContain("They stop reading this channel unless");
    expect(html).toContain(">Remove<");
    expect(html).toContain(">Cancel<");
  });

  it("holds no confirmation while no grant is chosen", () => {
    const html = renderToStaticMarkup(
      <I18nProvider initialPreference="en" systemLanguages={["en"]}>
        <ScopedChannelAccessRevokeDialog
          spaceId={SPACE_ID}
          channelId={CHANNEL_ID}
          target={null}
          onClose={() => {}}
        />
      </I18nProvider>,
    );
    expect(html).toContain("<dialog");
    expect(html).not.toContain("Remove access for");
  });
});

describe("ScopedChannelSettingsPanel", () => {
  it("titles the channel's settings and holds its Access section", () => {
    const html = renderToStaticMarkup(
      <I18nProvider initialPreference="en" systemLanguages={["en"]}>
        <ScopedChannelSettingsPanel
          spaceId={SPACE_ID}
          channelId={CHANNEL_ID}
          channelName="staff"
          accessEntry={accessEntry([FOUNDING])}
          membersEntry={{
            kind: "members",
            spaceId: SPACE_ID,
            status: "ready",
            members: MEMBERS,
            requestGeneration: 1,
            errorCode: null,
          }}
          rolesEntry={{
            kind: "roles",
            spaceId: SPACE_ID,
            status: "ready",
            roles: ROLES,
            requestGeneration: 1,
            errorCode: null,
          }}
          onClose={() => {}}
        />
      </I18nProvider>,
    );
    expect(html).toContain("#staff settings");
    expect(html).toContain(">Access<");
    expect(html).toContain(`>${"1".repeat(12)} (you)<`);
    expect(html).toContain('aria-label="Close panel"');
  });
});
