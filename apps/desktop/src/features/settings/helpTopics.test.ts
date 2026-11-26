import { describe, expect, it } from "vitest";

import { enCatalog } from "../../i18n/catalogs/en";
import { trCatalog } from "../../i18n/catalogs/tr";
import type { MessageCatalog } from "../../i18n/types";
import { helpTopics } from "./helpTopics";

/** Words the product copy rules keep out of user-facing text. */
const JARGON = /\b(epoch|pkarr|governance|iroh|gossip|dht|quic|alpn|webxdc|blake3|hash)\b/i;

const ids = (catalog: MessageCatalog) =>
  helpTopics(catalog.help).map((topic) => [topic.id, topic.entries.map((entry) => entry.id)]);

describe("helpTopics", () => {
  it("hides the GIPHY answer while GIPHY is hidden and keeps it for when it comes back", () => {
    const entries = (giphy: boolean) =>
      helpTopics(enCatalog.help, giphy).flatMap((topic) => topic.entries.map((entry) => entry.id));
    expect(entries(false)).not.toContain("media.gifs");
    expect(entries(true)).toContain("media.gifs");
    expect(helpTopics(enCatalog.help).flatMap((topic) => topic.entries.map((entry) => entry.id)))
      .toEqual(entries(false));
  });

  it("lists the same topics and entries in English and Turkish, in the same order", () => {
    expect(ids(trCatalog)).toEqual(ids(enCatalog));
  });

  it("gives every entry a unique id, a question and a short answer", () => {
    for (const catalog of [enCatalog, trCatalog] as MessageCatalog[]) {
      const topics = helpTopics(catalog.help);
      const entryIds = topics.flatMap((topic) => topic.entries.map((entry) => entry.id));
      expect(new Set(entryIds).size).toBe(entryIds.length);
      for (const topic of topics) {
        expect(topic.title.trim()).not.toBe("");
        expect(topic.entries.length).toBeGreaterThan(0);
        for (const entry of topic.entries) {
          expect(entry.q.trim()).not.toBe("");
          expect(entry.a.trim()).not.toBe("");
          expect(entry.a.length).toBeLessThanOrEqual(320);
        }
      }
    }
  });

  it("keeps protocol jargon out of the text", () => {
    for (const catalog of [enCatalog, trCatalog] as MessageCatalog[]) {
      for (const topic of helpTopics(catalog.help)) {
        for (const text of [topic.title, ...topic.entries.flatMap((entry) => [entry.q, entry.a])]) {
          expect(text).not.toMatch(JARGON);
        }
      }
    }
  });
});
