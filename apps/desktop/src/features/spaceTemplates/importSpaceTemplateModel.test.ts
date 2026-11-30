import { describe, expect, it } from "vitest";

import type { SpaceTemplatePlan } from "./format";
import { spaceTemplateCounts, spaceTemplateInputPlan } from "./importSpaceTemplateModel";
import { encodeSpaceTemplateLink } from "./serializeSpaceTemplate";

const plan: SpaceTemplatePlan = {
  name: "Book club",
  description: "A quiet place.",
  locale: "en",
  icon: null,
  accent: null,
  categories: ["Info", "Reading"],
  channels: [
    { name: "welcome", kind: "text", category: "Info", topic: null, slowMode: 0, forumTags: [], readOnlyFor: [], writers: [], privateTo: [] },
    { name: "general", kind: "text", category: "Info", topic: null, slowMode: 0, forumTags: [], readOnlyFor: [], writers: [], privateTo: [] },
    { name: "lounge", kind: "voice", category: null, topic: null, slowMode: 0, forumTags: [], readOnlyFor: [], writers: [], privateTo: [] },
    { name: "spoilers", kind: "forum", category: "Reading", topic: null, slowMode: 0, forumTags: [], readOnlyFor: [], writers: [], privateTo: [] },
  ],
  roles: [{ name: "Host", color: null, permissions: ["view_channel"], hoist: false }],
  automod: null,
  joinGuard: null,
  welcome: null,
  suggestedBots: [],
  onboarding: null,
  stickerPacks: [],
};

describe("the import dialog's input rules", () => {
  it("decodes a template link locally and contacts nobody", () => {
    const link = encodeSpaceTemplateLink(plan);
    expect(link).not.toBeNull();
    expect(spaceTemplateInputPlan(link!)).toEqual({ kind: "embedded", text: expect.stringContaining('"format"') });
  });

  it("refuses a template prefix that does not decode", () => {
    expect(spaceTemplateInputPlan("yappers-template:!!!")).toEqual({ kind: "invalid" });
  });

  it("sends GitHub paths and https JSON to the host's safe fetcher", () => {
    expect(spaceTemplateInputPlan("github:owner/repo/templates/book")).toEqual({
      kind: "fetch",
      host: "raw.githubusercontent.com",
    });
    expect(spaceTemplateInputPlan("https://example.com/space-template.json")).toEqual({
      kind: "fetch",
      host: "example.com",
    });
    expect(spaceTemplateInputPlan("https://github.com/owner/repo/tree/main/templates/book")).toEqual({
      kind: "fetch",
      host: "raw.githubusercontent.com",
    });
  });

  it("refuses anything else before a request", () => {
    expect(spaceTemplateInputPlan("")).toEqual({ kind: "invalid" });
    expect(spaceTemplateInputPlan("owner/repo")).toEqual({ kind: "invalid" });
    expect(spaceTemplateInputPlan("http://example.com/space-template.json")).toEqual({ kind: "invalid" });
    expect(spaceTemplateInputPlan("https://example.com/space.txt")).toEqual({ kind: "invalid" });
  });

  it("counts channels by kind, categories and roles for the preview", () => {
    expect(spaceTemplateCounts(plan)).toEqual({
      channels: 4,
      categories: 2,
      roles: 1,
      text: 2,
      voice: 1,
      forum: 1,
    });
  });
});
