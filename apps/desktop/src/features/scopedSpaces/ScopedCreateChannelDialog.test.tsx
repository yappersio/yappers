import { renderToStaticMarkup } from "react-dom/server";
import { MemoryRouter } from "react-router";
import { describe, expect, it } from "vitest";

import type { ScopedChannelGrantee } from "../../bridge/scopedChannelAccessBridge";
import type { ScopedRoleSummary } from "../../bridge/scopedRolesBridge";
import type { ScopedSpaceMember } from "../../bridge/scopedSpacesBridge";
import { I18nProvider } from "../../i18n/I18nProvider";
import { byRole, countRole, describedBy, isChecked } from "../../test/markup";

import { ScopedChannelAccessFields } from "./ScopedChannelAccessFields";
import { ScopedCreateChannelDialog, ScopedCreateChannelFields } from "./ScopedCreateChannelDialog";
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

const ROLES: ScopedRoleSummary[] = [{ roleId: "5".repeat(64), name: "Writers", permissions: [], memberCount: 1 }];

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

describe("ScopedChannelAccessFields", () => {
  it("offers open, private and announcement channels as choice cards, each described", () => {
    const html = renderFields({ kind: "open" });
    expect(html).toContain("Who can use this channel");
    expect(countRole(html, "radio")).toBe(3);
    expect(isChecked(html, "Open channel")).toBe(true);
    expect(isChecked(html, "Private channel")).toBe(false);
    expect(describedBy(html, "radio", "Open channel")).toBe("Every member reads and writes.");
    expect(html).toContain("The owner and Admins always can.");
    expect(describedBy(html, "radio", "Announcement channel")).toBe(
      "Every member reads. Only the members and roles you pick write.",
    );
    // An open channel picks nobody.
    expect(countRole(html, "checkbox")).toBe(0);
  });

  it("picks who reads and writes a private channel among the roles and the other plain members", () => {
    const html = renderFields({ kind: "private", chosen: [{ kind: "role", roleId: "5".repeat(64) }] });
    expect(isChecked(html, "Private channel")).toBe(true);
    expect(html).toContain("Who can read and write");
    // One role and the two plain members: never the local account (the
    // creator), the owner or an Admin.
    expect(countRole(html, "checkbox")).toBe(3);
    expect(isChecked(html, "Writers")).toBe(true);
    expect(isChecked(html, "3".repeat(12))).toBe(false);
    expect(isChecked(html, "4".repeat(12))).toBe(false);
    expect(html).not.toContain(`>${"1".repeat(12)}<`);
    expect(html).not.toContain(`>${"2".repeat(12)}<`);
  });

  it("picks who writes an announcement channel", () => {
    const html = renderFields({ kind: "announcement" });
    expect(isChecked(html, "Announcement channel")).toBe(true);
    expect(html).toContain("Who can write");
    expect(countRole(html, "checkbox")).toBe(3);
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

describe("ScopedCreateChannelFields", () => {
  function render(locale: "en" | "tr" = "en") {
    return renderToStaticMarkup(
      <I18nProvider initialPreference={locale} systemLanguages={[locale]}>
        <ScopedCreateChannelFields
          name=""
          onNameChange={() => {}}
          nameError={null}
          channelType="text"
          onChannelTypeChange={() => {}}
          kind="open"
          onKindChange={() => {}}
          chosen={[]}
          onToggle={() => {}}
          members={MEMBERS}
          roles={ROLES}
          loading={false}
        />
      </I18nProvider>,
    );
  }

  it("asks for a name, the channel type and the access, text and open by default", () => {
    const html = render();
    expect(html).toContain("Channel name");
    expect(html).toMatch(/maxlength="200"/i);
    expect(html).toContain("Channel type");
    expect(isChecked(html, "Text channel")).toBe(true);
    expect(isChecked(html, "Voice channel")).toBe(false);
    expect(describedBy(html, "radio", "Text channel")).toBe("Messages and files");
    expect(describedBy(html, "radio", "Voice channel")).toBe("Talk live");
    expect(isChecked(html, "Open channel")).toBe(true);
    // Nothing is created, so no refusal shows.
    expect(html).not.toContain('role="alert"');
  });

  it("speaks Turkish", () => {
    const html = render("tr");
    expect(html).toContain("Kanal ad\u0131");
    expect(isChecked(html, "Metin kanal\u0131")).toBe(true);
    expect(html).not.toContain("Channel name");
    expect(countRole(html, "radio")).toBe(5);
  });
});

describe("ScopedCreateChannelDialog", () => {
  it("is a Hub dialog, never a native one, and renders nothing while closed", () => {
    const html = renderToStaticMarkup(
      <MemoryRouter>
        <I18nProvider initialPreference="en" systemLanguages={["en"]}>
          <ScopedCreateChannelDialog accountId="acc-1" spaceId={SPACE_ID} open={false} onClose={() => {}} />
        </I18nProvider>
      </MemoryRouter>,
    );
    expect(html).not.toContain("<dialog");
    expect(html).not.toContain("Channel name");
    expect(byRole(html, "dialog")).toBeNull();
  });
});
