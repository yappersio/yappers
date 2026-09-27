import { renderToStaticMarkup } from "react-dom/server";
import { MemoryRouter } from "react-router";
import { describe, expect, it } from "vitest";

import type { ScopedChannelGrantee } from "../../bridge/scopedChannelAccessBridge";
import type { ScopedRoleSummary } from "../../bridge/scopedRolesBridge";
import type { ScopedSpaceMember } from "../../bridge/scopedSpacesBridge";
import { I18nProvider } from "../../i18n/I18nProvider";

import { ScopedChannelAccessFields } from "./ScopedChannelAccessFields";
import { ScopedCreateChannelDialog } from "./ScopedCreateChannelDialog";
import type { ScopedChannelAccessKind } from "./scopedChannelAccessModel";

const SPACE_ID = "a".repeat(64);

function member(byte: string, overrides: Partial<ScopedSpaceMember> = {}): ScopedSpaceMember {
  return {
    accountId: byte.repeat(64),
    isOwner: false,
    isLocal: false,
    displayName: null,
    membershipOperationId: "e".repeat(64),
    isAdmin: false,
    roleIds: [],
    ...overrides,
  };
}

const MEMBERS: ScopedSpaceMember[] = [
  member("1", { isOwner: true, isLocal: true }),
  member("2", { isAdmin: true }),
  member("3"),
  member("4"),
];

const ROLES: ScopedRoleSummary[] = [
  { roleId: "5".repeat(64), name: "Writers", permissions: [], memberCount: 1 },
];

function renderFields({
  kind,
  chosen = [],
  members = MEMBERS,
  roles = ROLES,
  loading = false,
}: {
  kind: ScopedChannelAccessKind;
  chosen?: readonly ScopedChannelGrantee[];
  members?: readonly ScopedSpaceMember[];
  roles?: readonly ScopedRoleSummary[];
  loading?: boolean;
}) {
  return renderToStaticMarkup(
    <I18nProvider initialPreference="en" systemLanguages={["en"]}>
      <ScopedChannelAccessFields
        kind={kind}
        chosen={chosen}
        members={members}
        roles={roles}
        loading={loading}
        disabled={false}
        onKindChange={() => {}}
        onToggle={() => {}}
      />
    </I18nProvider>,
  );
}

/** The markup of the one checkbox row naming `name`. */
function optionRow(html: string, name: string): string {
  const row = html
    .split('class="scoped-channel-grantee-option"')
    .find((part) => part.includes(`>${name}</span>`));
  if (row === undefined) throw new Error(`no option is named ${name}`);
  return row;
}

function count(html: string, text: string): number {
  return html.split(text).length - 1;
}

describe("ScopedChannelAccessFields", () => {
  it("offers open, private and announcement channels, each with what it means", () => {
    const html = renderFields({ kind: "open" });
    expect(html).toContain("Who can use this channel");
    expect(count(html, 'type="radio"')).toBe(3);
    expect(html).toContain("Open channel");
    expect(html).toContain("Every member reads and writes.");
    expect(html).toContain("Private channel");
    expect(html).toContain("The owner and Admins always can.");
    expect(html).toContain("Announcement channel");
    expect(html).toContain("Every member reads. Only the members and roles you pick write.");
    expect(html).toMatch(/<input(?=[^>]*value="open")(?=[^>]*checked="")[^>]*>/);
    // An open channel picks nobody.
    expect(html).not.toContain('type="checkbox"');
  });

  it("picks who reads and writes a private channel among the roles and the other plain members", () => {
    const html = renderFields({
      kind: "private",
      chosen: [{ kind: "role", roleId: "5".repeat(64) }],
    });
    expect(html).toMatch(/<input(?=[^>]*value="private")(?=[^>]*checked="")[^>]*>/);
    expect(html).toContain("Who can read and write");
    // One role and the two plain members: never the local account (the
    // creator), the owner or an Admin.
    expect(count(html, 'type="checkbox"')).toBe(3);
    expect(optionRow(html, "Writers")).toContain('checked=""');
    expect(optionRow(html, "3".repeat(12))).not.toContain('checked=""');
    expect(optionRow(html, "4".repeat(12))).not.toContain('checked=""');
    expect(html).not.toContain(`>${"1".repeat(12)}<`);
    expect(html).not.toContain(`>${"2".repeat(12)}<`);
  });

  it("picks who writes an announcement channel", () => {
    const html = renderFields({ kind: "announcement" });
    expect(html).toMatch(/<input(?=[^>]*value="announcement")(?=[^>]*checked="")[^>]*>/);
    expect(html).toContain("Who can write");
    expect(count(html, 'type="checkbox"')).toBe(3);
  });

  it("says so while the members and roles load, and when there is nobody to pick", () => {
    expect(renderFields({ kind: "private", members: [], roles: [], loading: true })).toContain(
      "Loading members and roles",
    );
    expect(renderFields({ kind: "private", members: [MEMBERS[0]], roles: [] })).toContain(
      "There are no roles or other members to pick yet.",
    );
  });
});

describe("ScopedCreateChannelDialog", () => {
  it("asks for a name, the channel type and the access choice, text and open by default", () => {
    const html = renderToStaticMarkup(
      <MemoryRouter>
        <I18nProvider initialPreference="en" systemLanguages={["en"]}>
          <ScopedCreateChannelDialog
            accountId="acc-1"
            spaceId={SPACE_ID}
            open={false}
            onClose={() => {}}
          />
        </I18nProvider>
      </MemoryRouter>,
    );
    expect(html).toContain("<dialog");
    expect(html).toContain("Create a channel");
    expect(html).toContain("Channel name");
    // Plan slice V9: text or voice, text by default.
    expect(html).toContain("Channel type");
    expect(html).toMatch(/<input(?=[^>]*value="text")(?=[^>]*checked="")[^>]*>/);
    expect(html).toMatch(/<input(?=[^>]*value="voice")[^>]*>/);
    expect(html).not.toMatch(/<input(?=[^>]*value="voice")(?=[^>]*checked="")[^>]*>/);
    expect(html).toContain("Voice channel");
    expect(html).toContain("Talk together live. No messages.");
    expect(html).toMatch(/<input(?=[^>]*value="open")(?=[^>]*checked="")[^>]*>/);
    expect(html).toContain("Private channel");
    expect(html).toContain("Announcement channel");
    expect(html).toContain(">Create<");
    expect(html).toContain(">Cancel<");
    // Nothing is created, so no refusal shows.
    expect(html).not.toContain('role="alert"');
  });
});
