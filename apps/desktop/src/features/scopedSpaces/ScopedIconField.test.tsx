import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";

import { enCatalog } from "../../i18n/catalogs/en";
import { I18nProvider } from "../../i18n/I18nProvider";
import { GAME_ICONS } from "../../shared/ui/icons/game/icons";
import { loadGameIcons } from "../../shared/ui/icons/game/registry";
import { byRole } from "../../test/markup";

import { ScopedChannelIconSection } from "./ScopedChannelIconSection";
import { ScopedIconField, type ScopedIconFieldWords } from "./ScopedIconField";

const WORDS: ScopedIconFieldWords = {
  none: "No badge",
  choose: "Choose badge",
  change: "Change badge",
  remove: "Remove badge",
  missing: "That badge is gone.",
};

function field(value: string | null, disabled = false): string {
  return renderToStaticMarkup(
    <I18nProvider initialPreference="en" systemLanguages={["en"]}>
      <ScopedIconField value={value} onValueChange={() => {}} words={WORDS} disabled={disabled} />
    </I18nProvider>,
  );
}

describe("ScopedIconField before the icon library has loaded", () => {
  it("shows the icon's place empty and does not call the icon missing", () => {
    const html = field("crown");
    expect(html).toContain('data-state="empty"');
    expect(html).not.toContain(WORDS.missing);
    expect(byRole(html, "button", "Change badge")).not.toBeNull();
    expect(byRole(html, "button", "Remove badge")).not.toBeNull();
  });
});

describe("ScopedIconField", () => {
  it("offers Choose for no icon, with its name, and no Remove", async () => {
    await loadGameIcons();
    const html = field(null);
    expect(html).toContain("No badge");
    expect(byRole(html, "button", "Choose badge")).not.toBeNull();
    expect(byRole(html, "button", "Remove badge")).toBeNull();
    // No library icon is drawn; the slashed circle stands for none.
    expect(html).not.toContain('data-scope="game-icon"');
    expect(html).toContain("lucide-ban");
  });

  it("shows the icon chosen by the library's name, with Change and Remove", async () => {
    await loadGameIcons();
    const html = field("crown");
    expect(html).toContain('data-icon="crown"');
    expect(html).toContain(GAME_ICONS.crown.name);
    expect(byRole(html, "button", "Change badge")).not.toBeNull();
    expect(byRole(html, "button", "Remove badge")).not.toBeNull();
    expect(html).not.toContain(WORDS.missing);
  });

  it("keeps the picker shut until Change is pressed, and says it is shut", async () => {
    await loadGameIcons();
    const html = field("crown");
    const change = byRole(html, "button", "Change badge");
    expect(change?.attrs["aria-expanded"]).toBe("false");
    expect(html).not.toContain('data-scope="icon-picker"');
    expect(html.includes("listbox")).toBe(false);
  });

  it("keeps an icon the library no longer has, names it and says so, with Remove to end it", async () => {
    await loadGameIcons();
    const html = field("retired-icon");
    expect(html).toContain("retired-icon");
    expect(html).toContain(WORDS.missing);
    expect(byRole(html, "status")).not.toBeNull();
    expect(byRole(html, "button", "Remove badge")).not.toBeNull();
    expect(html).not.toContain('data-icon="retired-icon"');
  });

  it("locks its buttons while disabled", async () => {
    await loadGameIcons();
    const html = field("crown", true);
    expect(byRole(html, "button", "Change badge")?.attrs["aria-disabled"]).toBe("true");
    expect(byRole(html, "button", "Remove badge")?.attrs["aria-disabled"]).toBe("true");
  });
});

describe("ScopedChannelIconSection", () => {
  function section(icon: string | null, locale: "en" | "tr" = "en"): string {
    return renderToStaticMarkup(
      <I18nProvider initialPreference={locale} systemLanguages={[locale]}>
        <ScopedChannelIconSection spaceId={"a".repeat(64)} channelId={"b".repeat(64)} icon={icon} />
      </I18nProvider>,
    );
  }

  it("is the channel's Icon section: its icon by name, to change or remove", async () => {
    await loadGameIcons();
    const html = section("flame");
    expect(byRole(html, "heading", "Icon")).not.toBeNull();
    expect(byRole(html, "region", "Icon")).not.toBeNull();
    expect(html).toContain('data-icon="flame"');
    expect(byRole(html, "button", "Change icon")).not.toBeNull();
    expect(byRole(html, "button", "Remove icon")).not.toBeNull();
    // Nothing is saving and nothing failed, so the reserved line is empty.
    expect(html).toContain('role="status"');
    expect(html).not.toContain("Saving the icon");
    expect(html).not.toContain('role="alert"');
  });

  it("offers Choose icon for a channel with none", async () => {
    await loadGameIcons();
    const html = section(null);
    expect(html).toContain("No icon");
    expect(byRole(html, "button", "Choose icon")).not.toBeNull();
  });

  it("says an icon the library no longer has is gone, in the channel's own words", async () => {
    await loadGameIcons();
    expect(section("retired-icon")).toContain(enCatalog.createForms.channelIconMissing.replace("'", "&#x27;"));
  });

  it("speaks Turkish", async () => {
    await loadGameIcons();
    const html = section("flame", "tr");
    expect(byRole(html, "heading", "Simge")).not.toBeNull();
    expect(byRole(html, "button", "Simgeyi değiştir")).not.toBeNull();
    expect(byRole(html, "button", "Simgeyi kaldır")).not.toBeNull();
  });
});
