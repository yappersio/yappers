import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";

import { I18nProvider } from "../../../i18n/I18nProvider";
import { byRole } from "../../../test/markup";
import { CREATE_SPACE_START } from "../../scopedSpaces/scopedCreateSpaceFlow";

import { FirstSpaceDialogView } from "./FirstSpaceDialogView";
import { builtinSpaceTemplate } from "../../spaceTemplates/builtinSpaceTemplates";

function render(step: "list" | "details" = "list") {
  const template = step === "details" ? builtinSpaceTemplate("en", "gaming") : null;
  return renderToStaticMarkup(
    <I18nProvider initialPreference="en" systemLanguages={["en"]}>
      <FirstSpaceDialogView
        open
        firstRun
        portal={false}
        step={step}
        choice={step === "details" ? "gaming" : null}
        template={template}
        state={{ ...CREATE_SPACE_START, name: template === null ? "" : template.name }}
        previewUrl={null}
        busy={false}
        onChooseTemplate={() => {}}
        onChooseOwn={() => {}}
        onBack={() => {}}
        onNameChange={() => {}}
        onTemplateLocaleChange={() => {}}
        onAdmissionChange={() => {}}
        onIconPick={() => {}}
        onIconRemove={() => {}}
        onJoin={() => {}}
        onImportDiscord={() => {}}
        onCreate={() => {}}
        onClose={() => {}}
      />
    </I18nProvider>,
  );
}

describe("the first-Space window", () => {
  it("offers Make my own, the seven templates, the Discord row and the invite link", () => {
    const html = render();
    expect(byRole(html, "heading", "Create your first Space")).not.toBeNull();
    expect(byRole(html, "button", "Make my own")).not.toBeNull();
    for (const name of [
      "Gaming", "Friends", "Study group", "Community", "Creators", "School club", "Local community",
    ]) {
      expect(byRole(html, "button", name), name).not.toBeNull();
    }
    expect(byRole(html, "button", "Import a Discord server template")).not.toBeNull();
    expect(byRole(html, "button", "Already have an invite? Join a Space")).not.toBeNull();
  });

  it("shows the template's channels grouped by category in the name step", () => {
    const html = render("details");
    expect(byRole(html, "heading", "Name your Space")).not.toBeNull();
    expect(byRole(html, "textbox", "Space name")?.attrs.value).toBe("Gaming");
    expect(byRole(html, "combobox", "Template language")).not.toBeNull();
    expect(html).toContain("Channels, topics and the welcome are created in this language.");
    expect(html).toContain("Channels in this template");
    for (const category of ["Information", "Text channels", "Voice channels"]) {
      expect(html, category).toContain(category);
    }
    for (const name of [
      "welcome-and-rules", "announcements", "game-news", "Lobby", "Squad 1", "Squad 2",
    ]) {
      expect(html).toContain(name);
    }
  });
});
