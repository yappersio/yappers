import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";

import type { ScopedChannelAccessGrant } from "../../bridge/scopedChannelAccessBridge";
import type { ScopedRoleSummary } from "../../bridge/scopedRolesBridge";
import type { ScopedSpaceMember } from "../../bridge/scopedSpacesBridge";
import { enCatalog } from "../../i18n/catalogs/en";
import { I18nProvider } from "../../i18n/I18nProvider";
import { byRole } from "../../test/markup";

import { granteeChoices, ScopedChannelAccessRuleDialog } from "./ScopedChannelAccessRuleDialog";
import { scopedRevokeRequest } from "./ScopedChannelAccessRevokeDialog";
import { ScopedChannelAccessSection } from "./ScopedChannelAccessSection";
import { scopedGranteeName } from "./scopedChannelAccessModel";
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
  hasAvatar: false,
  profileRevision: null,
};
const ALICE: ScopedSpaceMember = {
  accountId: "2".repeat(64),
  isOwner: false,
  isLocal: false,
  displayName: null,
  membershipOperationId: "3".repeat(64),
  isAdmin: false,
  roleIds: [],
  hasAvatar: false,
  profileRevision: null,
};
const BOB: ScopedSpaceMember = { ...ALICE, accountId: "4".repeat(64) };
const MEMBERS = [LOCAL, ALICE, BOB];

const WRITERS: ScopedRoleSummary = {
  roleId: "5".repeat(64),
  name: "Writers",
  permissions: [],
  color: null,
  badge: null,
  hoist: false,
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

function renderDialog(editing: { grant: ScopedChannelAccessGrant; name: string } | null) {
  return renderToStaticMarkup(
    <I18nProvider initialPreference="en" systemLanguages={["en"]}>
      <ScopedChannelAccessRuleDialog
        open
        portal={false}
        onClose={() => {}}
        spaceId={SPACE_ID}
        channelId={CHANNEL_ID}
        grants={[FOUNDING, WRITERS_GRANT]}
        members={MEMBERS}
        roles={ROLES}
        editing={editing}
      />
    </I18nProvider>,
  );
}

const NAMING = { localAccountId: "", localName: null, youLabel: "You", contacts: [], memberNames: new Map() };

/** The add form's grantee labels for a list of grants. */
function granteeLabels(grants: ScopedChannelAccessGrant[]): string[] {
  return granteeChoices(
    grants,
    MEMBERS,
    ROLES,
    (grantee) => scopedGranteeName(grantee, MEMBERS, ROLES, enCatalog.scopedSpaces, NAMING),
    (grantee) => enCatalog.spaceAdmin.granteeKinds[grantee.kind],
  ).map((choice) => choice.label);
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
    expect(html).toMatch(/<span(?=[^>]*data-mode="read_only")[^>]*>Read only<\/span>/);
    expect(html).toMatch(/<span(?=[^>]*data-mode="read_write")[^>]*>Read and write<\/span>/);
    expect(html).toContain("Every member can read this channel.");
    // Each rule is edited in the dialog now: no "remove and add again" hint (owner 2026-10-03).
    expect(html).not.toContain("To change a permission");
  });

  it("offers Remove on each grant, naming its grantee, with no confirmation open yet", () => {
    const html = render(accessEntry([FOUNDING, WRITERS_GRANT]));
    expect(html).toContain('aria-label="Remove access for Writers"');
    expect(html).toContain('aria-label="Edit access for Writers"');
    expect(html).toContain(`aria-label="Remove access for ${"1".repeat(12)} (you)"`);
    expect(html).not.toContain("Remove access for Writers?");
  });

  it("says a channel with no grant to everyone is private", () => {
    const html = render(accessEntry([FOUNDING, WRITERS_GRANT]));
    expect(html).toContain("Private: only these grants, the owner and Admins can read this channel.");
    expect(html).not.toContain("Every member can read this channel.");
  });

  it("adds a rule from a button that opens a dialog, the list growing only by its rules (owner 2026-10-03)", () => {
    const html = render(accessEntry([FOUNDING, WRITERS_GRANT, ALICE_GRANT]));
    expect(byRole(html, "button", "Add rule")?.attrs["aria-haspopup"]).toBe("dialog");
    // No inline form under the list: the fields live in the dialog.
    expect(html).not.toContain("Choose who");
    expect(html).not.toContain("Can see earlier messages");
    expect(html).not.toContain('data-part="add"');
    expect(granteeLabels([FOUNDING, WRITERS_GRANT, ALICE_GRANT])).toEqual([
      "Everyone",
      "Readers",
      "4".repeat(12),
    ]);
  });

  it("asks in the dialog for who, the permission and earlier messages, with no caption restating them", () => {
    const html = renderDialog(null);
    expect(html).toContain(">Add access<");
    expect(html).toContain('placeholder="Choose who');
    // The combobox and the select are named for assistive technology, not captioned.
    expect(html).toContain('aria-label="Member or role"');
    expect(html).not.toContain(">Member or role<");
    expect(html).toMatch(/data-part="label"[^>]*data-visibility="hidden"[^>]*>Permission</);
    expect(html).toContain("Read and write");
    // The history choice (ADR 0055 plan slice S35d, owner decision 55), checked by default before
    // the Space's own history policy is read (no effects run in this markup tier).
    expect(html).toContain("Can see earlier messages");
    expect(html).toContain('checked=""');
    expect(html).toContain(">Add<");
  });

  it("edits a rule in the same dialog: its grantee fixed, its permission chosen", () => {
    const html = renderDialog({ grant: WRITERS_GRANT, name: "Writers" });
    expect(html).toContain(">Access for Writers<");
    expect(html).not.toContain("Choose who");
    expect(html).toContain("Read and write");
    expect(html).toContain(">Save<");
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

describe("scopedRevokeRequest", () => {
  it("names the grantee a revocation would end, as a danger confirmation", async () => {
    const request = scopedRevokeRequest(
      { grantId: WRITERS_GRANT.grantId, name: "Writers" },
      enCatalog.scopedSpaces,
      async () => ({ ok: true }),
    );
    expect(request.title).toBe("Remove access for Writers?");
    expect(request.description).toContain("They stop reading this channel unless");
    expect(request.confirmLabel).toBe("Remove");
    expect(request.tone).toBe("danger");
    await expect(request.action?.(new AbortController().signal)).resolves.toEqual({ ok: true });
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
          channelIcon={null}
          accessEntry={accessEntry([FOUNDING])}
          permissionsEntry={null}
          canEditPermissions={false}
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
