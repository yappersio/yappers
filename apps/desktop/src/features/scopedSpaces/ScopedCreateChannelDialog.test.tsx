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
import { ScopedCreateChannelDialog } from "./ScopedCreateChannelDialog";
import { ScopedCreateChannelDialogView } from "./ScopedCreateChannelDialogView";
import { ScopedCreateChannelFields } from "./ScopedCreateChannelFields";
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
    photoHash: null,
    profileRevision: null,
    automated: false,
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
      spaceId={"a".repeat(64)}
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
      "Only members and roles you pick can read and write. Owner and Admins always can.",
    );
    expect(countRole(html, "checkbox")).toBe(0);
    expect(html).not.toContain("Who can read and write");
  });

  it("speaks Turkish for an announcement channel's writers", () => {
    const html = renderAccess({ isPrivate: false, announcement: true, locale: "tr" });
    expect(html).toContain("Kimler yazabilir");
    expect(html).toContain("Herkes okur.");
    expect(html).not.toContain("Who can write");
  });
});

function renderFields({
  state = CREATE_CHANNEL_START,
  categories = [],
  settingsOpen = false,
  canInstallApps = false,
  appPhase = "gone",
  wide = false,
  locale = "en",
}: {
  state?: CreateChannelState;
  categories?: readonly ScopedCategorySummary[];
  settingsOpen?: boolean;
  canInstallApps?: boolean;
  appPhase?: "entering" | "visible" | "leaving" | "gone";
  wide?: boolean;
  locale?: "en" | "tr";
} = {}) {
  return inLocale(
    locale,
    <ScopedCreateChannelFields
      spaceId={"a".repeat(64)}
      state={state}
      categories={categories}
      members={MEMBERS}
      roles={ROLES}
      loading={false}
      settingsOpen={settingsOpen}
      onSettingsOpenChange={() => {}}
      canInstallApps={canInstallApps}
      appPhase={appPhase}
      wide={wide}
      onNameChange={() => {}}
      onChannelTypeChange={() => {}}
      onIconChange={() => {}}
      onTopicChange={() => {}}
      onSlowModeChange={() => {}}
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

  it("offers Announcement and, since webxdc S6, App room beside Text and Voice", () => {
    const html = renderFields();
    expect(countRole(html, "radio")).toBe(5);
    expect(byRole(html, "radio", "Announcement channel")).not.toBeNull();
    expect(describedBy(html, "radio", "App room")).toBe("One Yapp for everyone here");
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

  it("offers the optional Channel settings section, closed by default", () => {
    const html = renderFields();
    const trigger = byRole(html, "button", "Channel settings");
    expect(trigger).not.toBeNull();
    expect(trigger?.attrs["aria-expanded"]).toBe("false");
    expect(html).toContain("Optional. You can change these later.");
    // The content is present in the markup even while the disclosure is closed.
    expect(byRole(html, "textbox", "Topic")).not.toBeNull();
    expect(byRole(html, "combobox", "Slow mode")).not.toBeNull();
  });

  it("shows the disclosure open when asked", () => {
    const html = renderFields({ settingsOpen: true });
    expect(byRole(html, "button", "Channel settings")?.attrs["aria-expanded"]).toBe("true");
  });

  it("shows the topic and slow mode chosen, the topic tagged optional", () => {
    const html = renderFields({
      state: { ...CREATE_CHANNEL_START, topic: "Trip photos", slowModeSeconds: 60 },
    });
    const topic = byRole(html, "textbox", "Topic");
    expect(textContent(topic!)).toContain("Trip photos");
    expect(describedBy(html, "textbox", "Topic")).toBe("Shown in the channel's header. Optional.");
    expect(textContent(byRole(html, "combobox", "Slow mode")!)).toContain("1m");
    expect(describedBy(html, "combobox", "Slow mode")).toBe("How long members wait between messages.");
    expect(html).toContain(">Optional</span>");
  });

  it("shows the topic's error at the topic field", () => {
    const html = renderFields({
      state: { ...CREATE_CHANNEL_START, topicError: "That topic is too long." },
    });
    expect(html).toContain("That topic is too long.");
    expect(byRole(html, "textbox", "Topic")?.attrs["aria-invalid"]).toBe("true");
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
      state: {
        ...CREATE_CHANNEL_START,
        name: "news",
        createdChannelId: "b".repeat(64),
        categoryId: TRIPS,
        topic: "Trip photos",
        slowModeSeconds: 60,
      },
      categories: CATEGORIES,
    });
    expect(byRole(html, "textbox", "Channel name")?.attrs.disabled).toBeDefined();
    expect(byRole(html, "radio", "Voice channel")?.attrs.disabled).toBeDefined();
    expect(byRole(html, "radio", "Announcement channel")?.attrs.disabled).toBeDefined();
    expect(byRole(html, "button", "Choose icon")?.attrs["aria-disabled"]).toBe("true");
    expect(byRole(html, "textbox", "Topic")?.attrs.disabled).toBeDefined();
    expect(byRole(html, "combobox", "Slow mode")?.attrs.disabled).toBeDefined();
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
    expect(byRole(html, "button", "Kanal ayarları")).not.toBeNull();
    expect(html).toContain("İsteğe bağlı. Sonradan değiştirebilirsin.");
    expect(byRole(html, "textbox", "Konu")).not.toBeNull();
    expect(byRole(html, "combobox", "Yavaş mod")).not.toBeNull();
    expect(html).not.toContain("Channel settings");
    expect(byRole(html, "radio", "Uygulama odası")).not.toBeNull();
    expect(countRole(html, "radio")).toBe(5);
  });
});

describe("ScopedCreateChannelFields type-change motion", () => {
  it("keeps the picker mounted while it fades out, then removes it", () => {
    const appState = { ...CREATE_CHANNEL_START, channelKind: "app" as const };
    const entering = renderFields({ state: appState, canInstallApps: true, appPhase: "entering", wide: true });
    expect(entering).toContain('data-app-picker="entering"');
    expect(entering).toContain('data-state="entering"');
    expect(entering).toContain('data-wide=""');
    expect(entering).toContain("Pick from the catalog");
    expect(entering).toContain("Pick a Yapp to create this room.");

    const leaving = renderFields({ state: appState, canInstallApps: true, appPhase: "leaving", wide: true });
    expect(leaving).toContain('data-state="leaving"');
    expect(leaving).toContain('aria-hidden="true"');
    expect(leaving).toContain("Pick from the catalog");

    const gone = renderFields({ state: appState, canInstallApps: true, appPhase: "gone", wide: false });
    expect(gone).toContain('data-app-picker="gone"');
    expect(gone).not.toContain("Pick from the catalog");
    expect(gone).not.toContain("Pick a Yapp to create this room.");
  });
});

function labelState(html: string, name: string): string | undefined {
  const label = html.lastIndexOf("<label", html.indexOf(`>${name}<`));
  const tag = html.slice(label, html.indexOf(">", label));
  return tag.match(/data-state="([^"]+)"/)?.[1];
}

function renderDialog(
  state: CreateChannelState,
  { canInstallApps = false }: { canInstallApps?: boolean } = {},
) {
  return inLocale(
    "en",
    <ScopedCreateChannelDialogView
      spaceId={"a".repeat(64)}
      open
      portal={false}
      state={state}
      categories={CATEGORIES}
      members={MEMBERS}
      roles={ROLES}
      loading={false}
      canInstallApps={canInstallApps}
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
    expect(byRole(html, "dialog")?.attrs["data-size"]).toBe("md");
    expect(html).not.toContain("Pick from the catalog");
  });

  it("marks the chosen type card visibly, in every look's shared recipe", () => {
    const html = renderFields();
    expect(labelState(html, "Text channel")).toBe("checked");
    expect(labelState(html, "Voice channel")).toBe("unchecked");
  });

  it("widens into the two-column Yapp picker for an app room", () => {
    const html = renderDialog({ ...CREATE_CHANNEL_START, channelKind: "app" }, { canInstallApps: true });
    expect(byRole(html, "dialog")?.attrs["data-size"]).toBe("lg");
    expect(byRole(html, "dialog")?.attrs["data-create-channel"]).toBeDefined();
    expect(byRole(html, "dialog")?.attrs["data-app-picker"]).toBe("visible");
    expect(html).toContain("Pick from the catalog");
    expect(html).toContain("Your .xdc file");
    expect(html).toContain("Choose a .xdc file");
    expect(html).toContain("Pick a Yapp to create this room.");
    expect(byRole(html, "button", "Create")?.attrs["aria-disabled"]).toBe("true");
  });

  it("keeps the other kinds at the old width and without the picker", () => {
    for (const channelKind of ["text", "voice", "announcement", "forum"] as const) {
      const html = renderDialog({ ...CREATE_CHANNEL_START, channelKind }, { canInstallApps: true });
      expect(byRole(html, "dialog")?.attrs["data-size"]).toBe("md");
      expect(byRole(html, "dialog")?.attrs["data-app-picker"]).toBe("gone");
      expect(html).not.toContain("Pick from the catalog");
      expect(byRole(html, "button", "Create")?.attrs["aria-disabled"]).toBeUndefined();
    }
  });

  it("explains that only app installers can pick a Yapp when the account cannot", () => {
    const html = renderDialog({ ...CREATE_CHANNEL_START, channelKind: "app" });
    expect(html).not.toContain("Pick from the catalog");
    expect(html).toContain("Only people who can install apps can pick a Yapp here.");
    expect(byRole(html, "button", "Create")?.attrs["aria-disabled"]).toBeUndefined();
  });

  it("turns into Try again and Skip once the channel exists, with its settings still shown but locked", () => {
    const html = renderDialog({
      ...CREATE_CHANNEL_START,
      createdChannelId: "b".repeat(64),
      categoryId: TRIPS,
      topic: "Trip photos",
      slowModeSeconds: 60,
    });
    expect(byRole(html, "button", "Try again")).not.toBeNull();
    expect(byRole(html, "button", "Skip")).not.toBeNull();
    expect(byRole(html, "button", "Create")).toBeNull();
    expect(byRole(html, "button", "Cancel")).toBeNull();
    expect(byRole(html, "textbox", "Topic")?.attrs.disabled).toBeDefined();
    expect(byRole(html, "combobox", "Slow mode")?.attrs.disabled).toBeDefined();
    expect(byRole(html, "combobox", "Category")?.attrs.disabled).toBeUndefined();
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
