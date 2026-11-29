import { describe, expect, it, vi } from "vitest";

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(async () => ({ spaceId: "a".repeat(64), missing: [] })),
}));

import { invoke } from "@tauri-apps/api/core";

import { scopedCreateSpaceFromTemplatePlan } from "../../../bridge/spaceTemplatesBridge";

import { templateDraftForLanguage, withTemplateLanguage } from "./firstSpaceTemplateLanguage";

describe("the template language picker", () => {
  it("picking another language creates the Space from that locale's template", async () => {
    const english = templateDraftForLanguage("en", "gaming");
    const turkish = withTemplateLanguage(english, "tr", "gaming", false);

    expect(turkish.name).toBe("Oyun");
    expect(turkish.plan.locale).toBe("tr");
    expect(turkish.plan.categories).toEqual(["Bilgi", "Metin kanalları", "Ses kanalları"]);
    expect(turkish.plan.channels.map((channel) => channel.name)).toContain("genel");
    expect(turkish.plan.channels.map((channel) => channel.name)).toContain("hoş-geldin-ve-kurallar");
    expect(turkish.plan.welcome).toContain("#genel");
    expect(turkish.plan.roles).toEqual([]);

    await scopedCreateSpaceFromTemplatePlan(turkish.plan);
    expect(vi.mocked(invoke)).toHaveBeenCalledWith("scoped_create_space_from_template_plan", {
      plan: expect.objectContaining({
        name: "Oyun",
        roles: [],
        categories: ["Bilgi", "Metin kanalları", "Ses kanalları"],
      }),
    });
  });

  it("keeps the person's own name when they already edited it", () => {
    const english = templateDraftForLanguage("en", "gaming");
    const edited = { ...english, name: "Salı Oyunları" };
    const turkish = withTemplateLanguage(edited, "tr", "gaming", true);

    expect(turkish.name).toBe("Salı Oyunları");
    expect(turkish.plan.locale).toBe("tr");
  });

  it("startsWith the interface language's suggested name", () => {
    expect(templateDraftForLanguage("de", "study").name).toBe("Lerngruppe");
    expect(templateDraftForLanguage("pt-BR", "local").name).toBe("Comunidade local");
  });
});
