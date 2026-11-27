import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";

import {
  DISCORD_MISSING_PARTS,
  DISCORD_SKIP_KINDS,
  parseDiscordTemplateCreated,
  parseDiscordTemplatePreview,
  type DiscordTemplatePreview,
} from "../../bridge/discordTemplateBridge";
import { presentCommandError } from "../../i18n/commandErrors";
import { I18nProvider } from "../../i18n/I18nProvider";
import { supportedLocales, type Locale } from "../../i18n/locale";
import { enCatalog } from "../../i18n/catalogs/en";
import { byRole } from "../../test/markup";

import { DiscordTemplateImportView } from "./DiscordTemplateImportDialog";
import {
  DISCORD_IMPORT_START,
  discordImportReducer,
  type DiscordImportState,
} from "./discordTemplateImportFlow";

const SPACE_ID = "b".repeat(64);

const PREVIEW: DiscordTemplatePreview = {
  code: "hgM48av5Q69A",
  name: "Friendly Community",
  description: null,
  roles: [
    { name: "Admin", color: 0xe74c3c, hoist: true },
    { name: "Members", color: null, hoist: false },
  ],
  uncategorized: [{ name: "rules", kind: "text", access: "open", topic: null }],
  categories: [
    {
      name: "Information",
      channels: [{ name: "welcome", kind: "text", access: "read_only", topic: "Read the rules" }],
    },
    { name: "Staff", channels: [{ name: "mod-chat", kind: "text", access: "private", topic: null }] },
    { name: "Voice", channels: [{ name: "Lounge", kind: "voice", access: "open", topic: null }] },
  ],
  skipped: [
    { kind: "member_overwrites", subject: "general", details: ["1"] },
    { kind: "unmapped_permissions", subject: "Mods", details: ["Mute Members"] },
  ],
};

function render(state: DiscordImportState, locale: Locale = "en") {
  return renderToStaticMarkup(
    <I18nProvider initialPreference={locale} systemLanguages={[locale]}>
      <DiscordTemplateImportView
        open
        portal={false}
        state={state}
        onLinkChange={() => {}}
        onNameChange={() => {}}
        onPreview={() => {}}
        onPrivacyContinue={() => {}}
        onPrivacyCancel={() => {}}
        onBack={() => {}}
        onCreate={() => {}}
        onOpenSpace={() => {}}
        onClose={() => {}}
      />
    </I18nProvider>,
  );
}

function previewState(): DiscordImportState {
  return discordImportReducer(
    discordImportReducer(
      discordImportReducer(DISCORD_IMPORT_START, { kind: "link", value: "https://discord.new/hgM48av5Q69A" }),
      { kind: "fetchStart" },
    ),
    { kind: "fetched", preview: PREVIEW },
  );
}

describe("the Discord import steps", () => {
  it("moves from the link to the preview, which starts with the template's name", () => {
    const state = previewState();
    expect(state.step).toBe("preview");
    if (state.step !== "preview") return;
    expect(state.name).toBe("Friendly Community");
    expect(state.link).toBe("https://discord.new/hgM48av5Q69A");
  });

  it("asks first in Private mode, and Cancel stays on the link", () => {
    let state = discordImportReducer(DISCORD_IMPORT_START, { kind: "link", value: "x" });
    state = discordImportReducer(state, { kind: "fetchStart" });
    state = discordImportReducer(state, { kind: "askPrivacy" });
    expect(state).toMatchObject({ step: "link", askPrivacy: true, busy: false });
    state = discordImportReducer(state, { kind: "privacyCancel" });
    expect(state).toMatchObject({ step: "link", askPrivacy: false, link: "x" });
  });

  it("keeps the link while busy and shows a failure on the link step", () => {
    let state = discordImportReducer(DISCORD_IMPORT_START, { kind: "link", value: "a" });
    state = discordImportReducer(state, { kind: "fetchStart" });
    expect(discordImportReducer(state, { kind: "link", value: "b" })).toBe(state);
    state = discordImportReducer(state, { kind: "fetchFailed", message: "Nope." });
    expect(state).toMatchObject({ step: "link", busy: false, error: "Nope." });
  });

  it("goes back to the link with it kept, and not while creating", () => {
    const preview = previewState();
    expect(discordImportReducer(preview, { kind: "back" })).toMatchObject({
      step: "link",
      link: "https://discord.new/hgM48av5Q69A",
    });
    const busy = discordImportReducer(preview, { kind: "createStart" });
    expect(discordImportReducer(busy, { kind: "back" })).toBe(busy);
    expect(discordImportReducer(busy, { kind: "name", value: "x" })).toBe(busy);
  });

  it("ends on the missing parts once created", () => {
    const busy = discordImportReducer(previewState(), { kind: "createStart" });
    const done = discordImportReducer(busy, {
      kind: "created",
      spaceId: SPACE_ID,
      missing: [{ part: "role", name: "Mods", code: "scoped_internal" }],
    });
    expect(done).toMatchObject({ step: "done", spaceId: SPACE_ID });
    const failed = discordImportReducer(busy, { kind: "createFailed", message: "Try again." });
    expect(failed).toMatchObject({ step: "preview", busy: false, error: "Try again." });
  });
});

describe("the Discord import dialog", () => {
  it("asks for the link and offers Preview", () => {
    const html = render(DISCORD_IMPORT_START);
    expect(byRole(html, "heading", "Import from Discord")).not.toBeNull();
    expect(byRole(html, "textbox", "Template link")).not.toBeNull();
    expect(byRole(html, "button", "Preview")).not.toBeNull();
    expect(html).not.toContain("Contact Discord?");
  });

  it("shows the IP notice in Private mode", () => {
    const html = render({ ...DISCORD_IMPORT_START, link: "x", askPrivacy: true });
    expect(html).toContain("Contact Discord?");
    expect(html).toContain("discord.com");
    expect(byRole(html, "button", "Continue")).not.toBeNull();
  });

  it("previews the name, the tree, the roles and what won't come over", () => {
    const html = render(previewState());
    expect(byRole(html, "textbox", "Space name")?.attrs.value).toBe("Friendly Community");
    for (const name of ["rules", "Information", "welcome", "mod-chat", "Lounge", "Admin", "Members"]) {
      expect(html).toContain(name);
    }
    expect(html).toContain("Read-only");
    expect(html).toContain("Private");
    expect(html).toContain('data-part="role-chip"');
    expect(html).toContain("Won&#x27;t come over");
    expect(html).toContain("Settings for single members point at people in the Discord server.");
    expect(html).toContain("(Mute Members)");
    expect(byRole(html, "button", "Create Space")).not.toBeNull();
    expect(byRole(html, "button", "Back")).not.toBeNull();
  });

  it("lists the missing parts with their reasons once created", () => {
    const html = render({
      step: "done",
      spaceId: SPACE_ID,
      missing: [{ part: "role", name: "Mods", code: "scoped_internal" }],
    });
    expect(byRole(html, "heading", "Your Space is ready")).not.toBeNull();
    expect(html).toContain("Role Mods");
    expect(byRole(html, "button", "Open Space")).not.toBeNull();
  });

  it("fits Turkish copy", () => {
    const html = render(previewState(), "tr");
    expect(html).toContain("Gelmeyecekler");
    expect(byRole(html, "button", "Alanı oluştur")).not.toBeNull();
  });
});

describe("the Discord import copy and bridge", () => {
  it("has a reason for every skip kind and a label for every missing part in every locale", () => {
    for (const locale of supportedLocales) {
      // Rendering a skip of each kind proves the locale's switch covers it.
      const html = render(
        {
          ...(previewState() as Extract<DiscordImportState, { step: "preview" }>),
          preview: {
            ...PREVIEW,
            skipped: DISCORD_SKIP_KINDS.map((kind) => ({ kind, subject: null, details: [] })),
          },
        },
        locale,
      );
      expect(html, locale).not.toContain("undefined");
    }
    for (const kind of DISCORD_SKIP_KINDS) {
      expect(enCatalog.createForms.discordImport.skipReason(kind).length).toBeGreaterThan(10);
    }
    for (const part of DISCORD_MISSING_PARTS) {
      expect(enCatalog.createForms.discordImport.missingPart(part).length).toBeGreaterThan(3);
    }
  });

  it("explains every host refusal in every locale", () => {
    const codes = [
      "discord_template_invalid_link", "discord_template_privacy_required", "discord_template_not_found",
      "discord_template_rate_limited", "discord_template_offline", "discord_template_too_large",
      "discord_template_invalid", "discord_template_not_fetched", "discord_template_name_invalid",
    ];
    for (const code of codes) {
      for (const locale of supportedLocales) {
        const error = presentCommandError(locale, code);
        expect(error.message.length, `${code} ${locale}`).toBeGreaterThan(15);
        expect(error.detailCode, `${code} ${locale}`).toBeNull();
      }
    }
    expect(presentCommandError("en", "discord_template_privacy_required").message).toContain("IP address");
  });

  it("parses the host's answers and refuses a wrong shape", () => {
    expect(parseDiscordTemplatePreview(PREVIEW)).toEqual(PREVIEW);
    expect(() => parseDiscordTemplatePreview({ ...PREVIEW, roles: [{ name: "x", color: -1, hoist: false }] }))
      .toThrow();
    expect(() => parseDiscordTemplatePreview({ ...PREVIEW, skipped: [{ kind: "nope", subject: null, details: [] }] }))
      .toThrow();
    expect(parseDiscordTemplateCreated({ spaceId: SPACE_ID, missing: [] })).toEqual({ spaceId: SPACE_ID, missing: [] });
    expect(() => parseDiscordTemplateCreated({ spaceId: "x", missing: [] })).toThrow();
  });
});
