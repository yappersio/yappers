import type { ReactNode } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { MemoryRouter } from "react-router";
import { beforeAll, describe, expect, it } from "vitest";

import type { ScopedChannelGrantee } from "../../bridge/scopedChannelAccessBridge";
import type { ScopedRoleSummary } from "../../bridge/scopedRolesBridge";
import type { ScopedCategorySummary, ScopedSpaceMember } from "../../bridge/scopedSpacesBridge";
import { I18nProvider } from "../../i18n/I18nProvider";
import { loadGameIcons } from "../../shared/ui/icons/game/registry";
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
    hasAvatar: false,
    profileRevision: null,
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
  announcement = false,
  chosen = [],
  members = MEMBERS,
  roles = ROLES,
  loading = false,
  locale = "en",
}: {
  isPrivate: boolean;
  announcement?: boolean;
  chosen?: readonly ScopedChannelGrantee[];
  members?: readonly ScopedSpaceMember[];
  roles?: readonly ScopedRoleSummary[];
  loading?: boolean;
  locale?: "en" | "tr";
}) {
  return inLocale(
    locale,
    <ScopedChannelAccessFields
      isPrivate={isPrivate}
      announcement={announcement}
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

  it("asks who may write an announcement channel, with no private switch, the list always shown", () => {
    const html = renderAccess({
      isPrivate: false,
      announcement: true,
      chosen: [{ kind: "role", roleId: "5".repeat(64) }],
    });
    expect(byRole(html, "switch", "Private channel")).toBeNull();
    expect(html).toContain("Who can write");
    expect(html).not.toContain("Who can read and write");
    expect(html).toContain("Everyone in the Space can read it.");
    expect(html).toContain("You, the owner and Admins can always write");
    // The same picks as a private channel: the roles and the two plain members.
    expect(countRole(html, "checkbox")).toBe(3);
    expect(isChecked(html, "Writers")).toBe(true);
    expect(isChecked(html, "3".repeat(12))).toBe(false);
  });

  it("says so for an announcement channel with nobody to pick, and while the lists load", () => {
    expect(
      renderAccess({ isPrivate: false, announcement: true, members: [MEMBERS[0]], roles: [] }),
    ).toContain("There are no roles or other members to pick yet.");
    expect(
      renderAccess({ isPrivate: false, announcement: true, members: [], roles: [], loading: true }),
    ).toContain("Loading members and roles");
  });

  it("speaks Turkish for an announcement channel's writers", () => {
    const html = renderAccess({ isPrivate: false, announcement: true, locale: "tr" });
    expect(html).toContain("Kimler yazabilir");
    expect(html).toContain("Space&#x27;teki herkes okuyabilir.");
    expect(html).not.toContain("Who can write");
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
      onIconChange={() => {}}
      onCategoryChange={() => {}}
      onPrivateChange={() => {}}
      onToggle={() => {}}
    />,
  );
}

describe("ScopedCreateChannelFields", () => {
  beforeAll(async () => {
    await loadGameIcons();
  });

  it("asks for the type, the name, the icon and the private switch, text and public by default", () => {
    const html = renderFields();
    expect(html).toContain("Channel type");
    expect(isChecked(html, "Text channel")).toBe(true);
    expect(isChecked(html, "Voice channel")).toBe(false);
    expect(isChecked(html, "Announcement channel")).toBe(false);
    expect(describedBy(html, "radio", "Text channel")).toBe("Messages and files");
    expect(describedBy(html, "radio", "Voice channel")).toBe("Talk live");
    expect(describedBy(html, "radio", "Announcement channel")).toBe(
      "Everyone reads, chosen people write",
    );
    expect(html).toContain("Channel name");
    expect(html).toMatch(/maxlength="100"/i);
    expect(html).toContain(">Icon</span>");
    expect(html).toContain("No icon");
    expect(byRole(html, "button", "Choose icon")).not.toBeNull();
    expect(byRole(html, "button", "Remove icon")).toBeNull();
    expect(byRole(html, "switch", "Private channel")).not.toBeNull();
    expect(isChecked(html, "Private channel")).toBe(false);
    // Nothing is created, so no refusal shows.
    expect(html).not.toContain('role="alert"');
  });

  it("offers the third type card, Announcement, beside Text and Voice", () => {
    const html = renderFields();
    expect(countRole(html, "radio")).toBe(3);
    expect(byRole(html, "radio", "Announcement channel")).not.toBeNull();
  });

  it("shows the type, name and private choices made", () => {
    const html = renderFields({
      state: { ...CREATE_CHANNEL_START, name: "lounge", channelKind: "voice", isPrivate: true },
    });
    expect(isChecked(html, "Voice channel")).toBe(true);
    expect(isChecked(html, "Text channel")).toBe(false);
    expect(html).toContain('value="lounge"');
    expect(isChecked(html, "Private channel")).toBe(true);
    expect(html).toContain("Who can read and write");
  });

  it("shows an announcement channel with who writes it, and no private switch", () => {
    const html = renderFields({
      state: {
        ...CREATE_CHANNEL_START,
        name: "news",
        channelKind: "announcement",
        chosen: [{ kind: "role", roleId: "5".repeat(64) }],
      },
    });
    expect(isChecked(html, "Announcement channel")).toBe(true);
    expect(isChecked(html, "Text channel")).toBe(false);
    expect(byRole(html, "switch", "Private channel")).toBeNull();
    expect(html).toContain("Who can write");
    expect(isChecked(html, "Writers")).toBe(true);
  });

  it("shows the icon chosen by its name, with Change and Remove", () => {
    const html = renderFields({ state: { ...CREATE_CHANNEL_START, icon: "flame" } });
    expect(html).toContain('data-icon="flame"');
    expect(byRole(html, "button", "Change icon")).not.toBeNull();
    expect(byRole(html, "button", "Remove icon")).not.toBeNull();
    expect(byRole(html, "button", "Choose icon")).toBeNull();
    expect(html).not.toContain("No icon");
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
    expect(byRole(html, "radio", "Announcement channel")?.attrs.disabled).toBeDefined();
    expect(byRole(html, "button", "Choose icon")?.attrs["aria-disabled"]).toBe("true");
    expect(byRole(html, "switch", "Private channel")?.attrs.disabled).toBeDefined();
    expect(byRole(html, "combobox", "Category")?.attrs.disabled).toBeUndefined();
  });

  it("speaks Turkish", () => {
    const html = renderFields({ locale: "tr", categories: CATEGORIES });
    expect(html).toContain("Kanal adı");
    expect(isChecked(html, "Metin kanalı")).toBe(true);
    expect(html).not.toContain("Channel name");
    expect(byRole(html, "radio", "Duyuru kanalı")).not.toBeNull();
    expect(describedBy(html, "radio", "Duyuru kanalı")).toBe("Herkes okur, seçilenler yazar");
    expect(html).toContain(">Simge</span>");
    expect(byRole(html, "button", "Simge seç")).not.toBeNull();
    expect(byRole(html, "switch", "Özel kanal")).not.toBeNull();
    expect(textContent(byRole(html, "combobox", "Kategori")!)).toContain("Kategorisiz");
    expect(countRole(html, "radio")).toBe(3);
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
      onIconChange={() => {}}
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
  it("is a Yappers dialog, never a native one, and renders nothing while closed", () => {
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
