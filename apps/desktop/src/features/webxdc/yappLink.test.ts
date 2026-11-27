import { describe, expect, it } from "vitest";

import { parseOpenIntent } from "../../app/open-intents/parseOpenIntent";
import { YAPP_LINK_MAX_SRC, yappAddLink, yappLinkSource } from "./yappLink";

describe("the Yapp add link (frozen at the tag)", () => {
  it("takes an update document or a bundle on yappers.io below /yapps/", () => {
    for (const src of [
      "https://yappers.io/yapps/checklist.update.json",
      "https://yappers.io/yapps/apps/v2/chess.xdc",
    ]) {
      expect(yappLinkSource(src)).toBe(src);
      const parsed = parseOpenIntent(yappAddLink(src));
      expect(parsed).toEqual({ ok: true, intent: { kind: "add-yapp", src } });
    }
  });

  it("refuses every other source, as the host does before any request", () => {
    for (const src of [
      "http://yappers.io/yapps/checklist.xdc",
      "https://github.com/yappersio/yappers-official-yapps/releases/latest/download/checklist.update.json",
      "https://yappers.io/other/checklist.xdc",
      "https://yappers.io/yapps/",
      "https://yappers.io/yapps/checklist.json",
      "https://yappers.io/yapps/checklist.xdc?x=1",
      "https://yappers.io/yapps/checklist.xdc#top",
      "https://user:pass@yappers.io/yapps/checklist.xdc",
      "https://yappers.io:8443/yapps/checklist.xdc",
      "https://yappers.io/yapps/../secret.xdc",
      "javascript:alert(1)",
      `https://yappers.io/yapps/${"a".repeat(YAPP_LINK_MAX_SRC)}.xdc`,
    ]) {
      expect(yappLinkSource(src), src).toBeNull();
    }
  });

  it("opens the confirm sheet only for yapps/add with exactly one src", () => {
    const src = "https://yappers.io/yapps/checklist.update.json";
    expect(parseOpenIntent(`yappers://yapps/remove?src=${encodeURIComponent(src)}`).ok).toBe(false);
    expect(parseOpenIntent("yappers://yapps/add").ok).toBe(false);
    expect(parseOpenIntent(`yappers://yapps/add?url=${encodeURIComponent(src)}`).ok).toBe(false);
    expect(parseOpenIntent(`yappers://yapps/add?src=${encodeURIComponent(src)}&src=x`).ok).toBe(false);
    // A source the host would refuse still reaches the sheet, which says why and fetches nothing.
    expect(parseOpenIntent("yappers://yapps/add?src=https%3A%2F%2Fexample.com%2Fx.xdc")).toEqual({
      ok: true,
      intent: { kind: "add-yapp", src: "https://example.com/x.xdc" },
    });
  });
});
