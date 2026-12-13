import { describe, expect, it } from "vitest";

import { enCatalog } from "../../i18n/catalogs/en";

describe("the AI sent label", () => {
  it("names the bot and who it wrote for, as plain text", () => {
    const text = enCatalog.bots.aiSent;
    expect(text.forYou("helper")).toBe("Sent by helper for you");
    expect(text.forPerson("helper", "Ada")).toBe("Sent by helper for Ada");
    expect(text.forYou("<b>x</b>")).toContain("<b>x</b>");
  });
});
