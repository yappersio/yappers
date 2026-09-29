import type { ReactNode } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { MemoryRouter } from "react-router";
import { describe, expect, it } from "vitest";

import type { ScopedChannelGrantee } from "../../bridge/scopedChannelAccessBridge";
import type { ScopedRoleSummary } from "../../bridge/scopedRolesBridge";
import type { ScopedCategorySummary, ScopedSpaceMember } from "../../bridge/scopedSpacesBridge";
import { I18nProvider } from "../../i18n/I18nProvider";
import { byRole, countRole, describedBy, isChecked, textContent } from "../../test/markup";

import { ScopedChannelAccessFields } from "./ScopedChannelAccessFields";
import {
  ScopedCreateChannelDialog,
  ScopedCreateChannelDialogView,
  ScopedCreateChannelFields,
} from "./ScopedCreateChannelDialog";
import { CREATE_CHANNEL_START, type CreateChannelState } from "./scopedCreateChannelFlow";

const SPACE_ID = "a".repeat(64);
const TRIPS = "c".repeat(64);
const FOOD = "d".repeat(64);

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

const ROLES: ScopedRoleSummary[] = [{ roleId: "5".repeat(64), name: "Writers", permissions: [], color: null, badge: null, hoist: false, memberCount: 1 }];

const CATEGORIES: ScopedCategorySummary[] = [
  { categoryId: TRIPS, name: "Trips" },
  { categoryId: FOOD, name: "Food" },
];

function inLocale(locale: "en" | "tr", node: ReactNode): string {
  return renderToStaticMarkup(
    <I18nProvider initialPreference={locale} systemLanguages={[locale]}>
      {node}
    </I18nProvider>,
  );
}

function renderAccess({
  isPrivate,
  chosen = [],
  members = MEMBERS,
  roles = ROLES,
  loading = false,
}: {
  isPrivate: boolean;
  chosen?: readonly ScopedChannelGrantee[];
  members?: readonly ScopedSpaceMember[];
  roles?: readonly ScopedRoleSummary[];
  loading?: boolean;
}) {
  return inLocale(
    "en",
    <ScopedChannelAccessFields
      isPrivate={isPrivate}
      chosen={chosen}
      members={members}
      roles={roles}
      loading={loading}
      disabled={false}
      onPrivateChange={() => {}}
      onToggle={() => {}}
    />,
  );
}

describe("ScopedChannelAccessFields", () => {
  it("offers a private switch, off by default, and picks nobody for an open channel", () => {
    const html = renderAccess({ isPrivate: false });
    expect(byRole(html, "switch", "Private channel")).not.toBeNull();
    expect(isChecked(html, "Private channel")).toBe(false);
    expect(describedBy(html, "switch", "Private channel")).toBe(
      "Only the members and roles you pick read and write it. The owner and Admins always can.",
    );
    expect(countRole(html, "checkbox")).toBe(0);
    expect(html).not.toContain("Who can read and write");
  });

  it("picks who reads and writes a private channel among the roles and the other plain members", () => {
    const html = renderAccess({ isPrivate: true, chosen: [{ kind: "role", roleId: "5".repeat(64) }] });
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

  it("says so while the members and roles load, and when there is nobody to pick", () => {
    expect(renderAccess({ isPrivate: true, members: [], roles: [], loading: true })).toContain(
      "Loading members and roles",
    );
    expect(renderAccess({ isPrivate: true, members: [MEMBERS[0]], roles: [] })).toContain(
      "There are no roles or other members to pick yet.",
    );
  });
});

function renderFields({
  state = CREATE_CHANNEL_START,
  categories = [],
  locale = "en",
}: {
  state?: CreateChannelState;
  categories?: readonly ScopedCategorySummary[];
  locale?: "en" | "tr";
} = {}) {
  return inLocale(
    locale,
    <ScopedCreateChannelFields
      state={state}
      categories={categories}
      members={MEMBERS}
      roles={ROLES}
      loading={false}
      onNameChange={() => {}}
      onChannelTypeChange={() => {}}
      onCategoryChange={() => {}}
      onPrivateChange={() => {}}
      onToggle={() => {}}
    />,
  );
}

describe("ScopedCreateChannelFields", () => {
  it("asks for the type, the name and the private switch, text and public by default", () => {
    const html = renderFields();
    expect(html).toContain("Channel type");
    expect(isChecked(html, "Text channel")).toBe(true);
    expect(isChecked(html, "Voice channel")).toBe(false);
    expect(describedBy(html, "radio", "Text channel")).toBe("Messages and files");
    expect(describedBy(html, "radio", "Voice channel")).toBe("Talk live");
    expect(html).toContain("Channel name");
    expect(html).toMatch(/maxlength="100"/i);
    expect(byRole(html, "switch", "Private channel")).not.toBeNull();
    expect(isChecked(html, "Private channel")).toBe(false);
    // Nothing is created, so no refusal shows.
    expect(html).not.toContain('role="alert"');
  });

  it("shows the type, name and private choices made", () => {
    const html = renderFields({
      state: { ...CREATE_CHANNEL_START, name: "lounge", channelType: "voice", isPrivate: true },
    });
    expect(isChecked(html, "Voice channel")).toBe(true);
    expect(isChecked(html, "Text channel")).toBe(false);
    expect(html).toContain('value="lounge"');
    expect(isChecked(html, "Private channel")).toBe(true);
    expect(html).toContain("Who can read and write");
  });

  it("shows the name's error at the name field", () => {
    const html = renderFields({ state: { ...CREATE_CHANNEL_START, nameError: "Enter a channel name." } });
    expect(html).toContain("Enter a channel name.");
    expect(byRole(html, "textbox", "Channel name")?.attrs["aria-invalid"]).toBe("true");
  });

  it("offers a category select only while the Space has categories, with No category chosen by default", () => {
    expect(byRole(renderFields(), "combobox", "Category")).toBeNull();

    const html = renderFields({ categories: CATEGORIES });
    const select = byRole(html, "combobox", "Category");
    expect(select).not.toBeNull();
    expect(textContent(select!)).toContain("No category");
  });

  it("shows the category chosen", () => {
    const html = renderFields({
      state: { ...CREATE_CHANNEL_START, categoryId: FOOD },
      categories: CATEGORIES,
    });
    const select = byRole(html, "combobox", "Category");
    expect(textContent(select!)).toContain("Food");
    expect(textContent(select!)).not.toContain("No category");
  });

  it("locks the fields but the category once the channel exists", () => {
    const html = renderFields({
      state: { ...CREATE_CHANNEL_START, name: "news", createdChannelId: "b".repeat(64), categoryId: TRIPS },
      categories: CATEGORIES,
    });
    expect(byRole(html, "textbox", "Channel name")?.attrs.disabled).toBeDefined();
    expect(byRole(html, "radio", "Voice channel")?.attrs.disabled).toBeDefined();
    expect(byRole(html, "switch", "Private channel")?.attrs.disabled).toBeDefined();
    expect(byRole(html, "combobox", "Category")?.attrs.disabled).toBeUndefined();
  });

  it("speaks Turkish", () => {
    const html = renderFields({ locale: "tr", categories: CATEGORIES });
    expect(html).toContain("Kanal adı");
    expect(isChecked(html, "Metin kanalı")).toBe(true);
    expect(html).not.toContain("Channel name");
    expect(byRole(html, "switch", "Özel kanal")).not.toBeNull();
    expect(textContent(byRole(html, "combobox", "Kategori")!)).toContain("Kategorisiz");
    expect(countRole(html, "radio")).toBe(2);
  });
});

function renderDialog(state: CreateChannelState) {
  return inLocale(
    "en",
    <ScopedCreateChannelDialogView
      open
      portal={false}
      state={state}
      categories={CATEGORIES}
      members={MEMBERS}
      roles={ROLES}
      loading={false}
      dirty={false}
      onNameChange={() => {}}
      onChannelTypeChange={() => {}}
      onCategoryChange={() => {}}
      onPrivateChange={() => {}}
      onToggle={() => {}}
      onSubmit={async () => undefined}
      onClose={() => {}}
    />,
  );
}

describe("ScopedCreateChannelDialogView", () => {
  it("is titled and offers Create and Cancel", () => {
    const html = renderDialog(CREATE_CHANNEL_START);
    expect(byRole(html, "heading", "Create a channel")).not.toBeNull();
    expect(byRole(html, "button", "Create")).not.toBeNull();
    expect(byRole(html, "button", "Cancel")).not.toBeNull();
    expect(byRole(html, "button", "Try again")).toBeNull();
  });

  it("turns into Try again and Skip once the channel exists, for the category move that is owed", () => {
    const html = renderDialog({ ...CREATE_CHANNEL_START, createdChannelId: "b".repeat(64), categoryId: TRIPS });
    expect(byRole(html, "button", "Try again")).not.toBeNull();
    expect(byRole(html, "button", "Skip")).not.toBeNull();
    expect(byRole(html, "button", "Create")).toBeNull();
    expect(byRole(html, "button", "Cancel")).toBeNull();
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
