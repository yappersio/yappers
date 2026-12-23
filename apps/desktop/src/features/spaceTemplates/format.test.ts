const nodeFs: string = "node:fs";
const { readFileSync } = (await import(/* @vite-ignore */ nodeFs)) as {
  readFileSync(path: URL, encoding: "utf8"): string;
};
import { describe, expect, it } from "vitest";

import { SCOPED_PERMISSIONS } from "../../bridge/scopedRolesBridge";
import { builtinSpaceTemplate, builtinSpaceTemplateSources, BUILTIN_TEMPLATE_IDS } from "./builtinSpaceTemplates";
import {
  SPACE_TEMPLATE_MAX_BYTES,
  type SpaceTemplatePlan,
} from "./format";
import { parseSpaceTemplate } from "./parseSpaceTemplate";
import {
  decodeSpaceTemplateLink,
  encodeSpaceTemplateLink,
  serializeSpaceTemplate,
  spaceTemplateShareLink,
} from "./serializeSpaceTemplate";

const EXAMPLE = JSON.parse(
  readFileSync(new URL("../../../../../testdata/space-templates/example.json", import.meta.url), "utf8"),
) as Record<string, unknown>;

function template(overrides: Record<string, unknown> = {}): string {
  return JSON.stringify({
    format: "yappers-space-template",
    version: 1,
    name: "Test Space",
    description: "A test.",
    categories: ["Info"],
    channels: [{ name: "general", kind: "text", category: "Info" }],
    roles: [],
    ...overrides,
  });
}

function plan(overrides: Partial<SpaceTemplatePlan> = {}): SpaceTemplatePlan {
  return {
    name: "Test Space",
    description: "A test.",
    locale: "en",
    icon: null,
    accent: null,
    categories: ["Info"],
    channels: [{
      name: "general", kind: "text", category: "Info", topic: null,
      slowMode: 0, forumTags: [], readOnlyFor: [], writers: [], privateTo: [],
    }],
    roles: [],
    automod: null,
    joinGuard: null,
    welcome: null,
    onboarding: null,
    suggestedBots: [],
    stickerPacks: [],
    ...overrides,
  };
}

describe("the Space template format", () => {
  it("reads the documented example into a fixed plan", () => {
    const result = parseSpaceTemplate(JSON.stringify(EXAMPLE));
    expect(result.ok).toBe(true);
    if (!result.ok) return;
    expect(result.plan.name).toBe("Book club");
    expect(result.plan.description).toBe("A quiet place for the monthly read.");
    expect(result.plan.locale).toBe("en");
    expect(result.plan.accent).toBe("#4f7cff");
    expect(result.plan.categories).toEqual(["Info", "Reading"]);
    expect(result.plan.channels.map((channel) => [channel.name, channel.kind])).toEqual([
      ["welcome", "text"], ["general", "text"], ["spoilers", "forum"],
    ]);
    expect(result.plan.channels[0].readOnlyFor).toEqual(["@everyone"]);
    expect(result.plan.channels[2].forumTags).toEqual(["Theory", "Finished"]);
    expect(result.plan.channels[2].slowMode).toBe(60);
    expect(result.plan.roles).toEqual([{
      name: "Host",
      color: 0xc9a227,
      permissions: ["manage_space", "send_message", "view_channel"],
      hoist: true,
    }]);
    expect(result.plan.automod).toEqual({
      linkMode: "allow",
      linkAction: "hold",
      linkExemptRole: "Host",
      linkDomains: ["example.com"],
      mentionLimit: 8,
      mentionAction: "hold",
      repeatCount: 4,
      repeatWindowSeconds: 20,
      rateCount: 20,
      exemptRoles: ["Host"],
    });
    expect(result.plan.joinGuard).toEqual({ lockdown: false, maxJoins: 20, perMinutes: 10 });
    expect(result.plan.welcome).toBe("Welcome! Say hello in #general.");
    expect(result.plan.suggestedBots).toHaveLength(1);
    expect(result.plan.stickerPacks).toHaveLength(1);
  });

  it("round trips an export through a file and a link", () => {
    const original = plan({
      icon: {
        mediaType: "image/png",
        base64: "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAusB9Wl2n1cAAAAASUVORK5CYII=",
      },
      roles: [{ name: "Host", color: 0xc9a227, permissions: ["kick", "view_channel"], hoist: true }],
      automod: {
        linkMode: "blockAll", linkAction: "hold", linkExemptRole: null,
        linkDomains: [], mentionLimit: 0, mentionAction: "block",
        repeatCount: 0, repeatWindowSeconds: 0, rateCount: 0, exemptRoles: [],
      },
      joinGuard: { lockdown: true, maxJoins: 0, perMinutes: 0 },
      welcome: "Welcome.",
      suggestedBots: [{ name: "Echo", source: "github:owner/repo/path", why: "Testing." }],
      stickerPacks: ["https://example.com/pack"],
    });
    const text = serializeSpaceTemplate(original);
    const first = parseSpaceTemplate(text);
    expect(first).toEqual({ ok: true, plan: original });
    const link = encodeSpaceTemplateLink(original);
    expect(link).not.toBeNull();
    const decoded = decodeSpaceTemplateLink(link!);
    expect(decoded).not.toBeNull();
    expect(parseSpaceTemplate(decoded!)).toEqual({ ok: true, plan: original });
  });

  it("round trips an onboarding through a file and a link", () => {
    const original = plan({
      roles: [{ name: "Elf", color: null, permissions: [], hoist: false }],
      onboarding: {
        welcome: "Hello",
        rules: ["Be kind", "No spam"],
        questions: [{
          title: "Race",
          multiple: false,
          required: true,
          options: [{ label: "Elf", roles: ["Elf"] }, { label: "Other", roles: [] }],
        }],
      },
    });
    expect(parseSpaceTemplate(serializeSpaceTemplate(original))).toEqual({ ok: true, plan: original });
    const link = encodeSpaceTemplateLink(original);
    expect(link).not.toBeNull();
    const decoded = decodeSpaceTemplateLink(link ?? "");
    expect(parseSpaceTemplate(decoded ?? "")).toEqual({ ok: true, plan: original });
  });

  it("reads an onboarding with defaults and drops empty rules", () => {
    const result = parseSpaceTemplate(template({
      roles: [{ name: "Elf" }],
      onboarding: {
        rules: ["  Be kind  ", "   "],
        questions: [{ title: " Race ", options: [{ label: " Elf ", roles: ["Elf"] }] }],
      },
    }));
    expect(result.ok).toBe(true);
    if (!result.ok) return;
    expect(result.plan.onboarding).toEqual({
      welcome: "",
      rules: ["Be kind"],
      questions: [{
        title: "Race",
        multiple: false,
        required: false,
        options: [{ label: "Elf", roles: ["Elf"] }],
      }],
    });
    // Nothing in it is no onboarding.
    expect(parseSpaceTemplate(template({ onboarding: { rules: ["  "] } }))).toMatchObject({
      ok: true,
      plan: { onboarding: null },
    });
    expect(parseSpaceTemplate(template({ onboarding: null }))).toMatchObject({
      ok: true,
      plan: { onboarding: null },
    });
  });

  it("enforces the onboarding's references, offerable roles and bounds", () => {
    const question = (over: Record<string, unknown> = {}) => ({
      title: "Race",
      options: [{ label: "Elf", roles: ["Elf"] }],
      ...over,
    });
    const code = (onboarding: unknown, roles: unknown[] = [{ name: "Elf" }]) => {
      const result = parseSpaceTemplate(template({ roles, onboarding }));
      return result.ok ? "ok" : result.code;
    };
    expect(code({ questions: [question()] })).toBe("ok");
    expect(code({ questions: [question({ options: [{ label: "Orc", roles: ["Orc"] }] })] })).toBe("reference");
    expect(code({ questions: [question()] }, [{ name: "Elf", permissions: ["kick"] }])).toBe("permission");
    expect(code({ questions: [question()] }, [{ name: "Elf", permissions: ["send_message"] }])).toBe("ok");
    expect(code("nope")).toBe("invalid");
    expect(code({ rules: "no" })).toBe("invalid");
    expect(code({ questions: [question({ multiple: "yes" })] })).toBe("invalid");
    expect(code({ questions: [question({ options: [] })] })).toBe("invalid");
    expect(code({ questions: [question({ title: "" })] })).toBe("name");
    expect(code({ questions: [question({ title: "a\nb" })] })).toBe("name");
    expect(code({ questions: [question({ options: [{ label: "x".repeat(61), roles: [] }] })] })).toBe("name");
    expect(code({ welcome: "w".repeat(1_001) })).toBe("bound");
    expect(code({ welcome: "w".repeat(1_000) })).toBe("ok");
    expect(code({ rules: Array.from({ length: 11 }, () => "r") })).toBe("bound");
    expect(code({ rules: ["r".repeat(301)] })).toBe("bound");
    expect(code({ questions: Array.from({ length: 5 }, () => question()) })).toBe("bound");
    const nine = Array.from({ length: 9 }, () => ({ label: "x", roles: [] }));
    expect(code({ questions: [question({ options: nine })] })).toBe("bound");
    const names = Array.from({ length: 17 }, (_, index) => `R${index}`);
    const answers = names.map((name) => ({ label: name, roles: [name] }));
    const defined = names.map((name) => ({ name }));
    const two = [question({ options: answers.slice(0, 8) }), question({ options: answers.slice(8, 16) })];
    expect(code({ questions: two }, defined)).toBe("ok");
    expect(code({ questions: [...two, question({ options: answers.slice(16) })] }, defined)).toBe("bound");
  });

  it("refuses a link for a template too large to share that way", () => {
    const large = plan({
      icon: { mediaType: "image/png", base64: "A".repeat(20_000) },
    });
    expect(spaceTemplateShareLink(large)).toEqual({ ok: false, reason: "too_large" });
    expect(encodeSpaceTemplateLink(large)).toBeNull();
  });

  it("covers every assignable permission and refuses an unknown name", () => {
    const all = parseSpaceTemplate(template({
      roles: [{ name: "All", permissions: [...SCOPED_PERMISSIONS].sort() }],
    }));
    expect(all.ok).toBe(true);
    if (all.ok) expect(all.plan.roles[0].permissions).toEqual([...SCOPED_PERMISSIONS].sort());
    expect(parseSpaceTemplate(template({
      roles: [{ name: "All", permissions: ["administrator"] }],
    }))).toEqual({ ok: false, code: "permission" });
  });

  it("ignores unknown fields, including deep unknown nesting", () => {
    const deep = `${"[".repeat(2_000)}0${"]".repeat(2_000)}`;
    const raw = template({
      future: { nested: { value: true } },
      name: "A Space",
      channels: [{ name: "general", kind: "text", future_channel_field: deep }],
    });
    const result = parseSpaceTemplate(raw);
    expect(result.ok).toBe(true);
    if (result.ok) {
      expect(result.plan.name).toBe("A Space");
      expect(result.plan.channels[0].name).toBe("general");
    }
  });

  it("refuses a malformed, foreign or newer document", () => {
    expect(parseSpaceTemplate("{")).toEqual({ ok: false, code: "not_json" });
    expect(parseSpaceTemplate(JSON.stringify({ version: 1 }))).toEqual({ ok: false, code: "format" });
    expect(parseSpaceTemplate(template({ version: 2 }))).toEqual({ ok: false, code: "version" });
    expect(parseSpaceTemplate(template({ channels: [{ name: "room", kind: "stage" }] })))
      .toEqual({ ok: false, code: "kind" });
  });

  it("enforces every file and list bound", () => {
    expect(parseSpaceTemplate("x".repeat(SPACE_TEMPLATE_MAX_BYTES + 1)))
      .toEqual({ ok: false, code: "too_large" });
    const channels = (count: number) => Array.from({ length: count }, (_, index) => ({
      name: `channel-${index}`, kind: "text",
    }));
    expect(parseSpaceTemplate(template({ channels: channels(200) })).ok).toBe(true);
    expect(parseSpaceTemplate(template({ channels: channels(201) }))).toEqual({ ok: false, code: "bound" });
    const categories = (count: number) => Array.from({ length: count }, (_, index) => `Category ${index}`);
    expect(parseSpaceTemplate(template({ categories: categories(50), channels: [] })).ok).toBe(true);
    expect(parseSpaceTemplate(template({ categories: categories(51), channels: [] })))
      .toEqual({ ok: false, code: "bound" });
    const roles = (count: number) => Array.from({ length: count }, (_, index) => ({ name: `Role ${index}` }));
    expect(parseSpaceTemplate(template({ roles: roles(100), channels: [] })).ok).toBe(true);
    expect(parseSpaceTemplate(template({ roles: roles(101), channels: [] })))
      .toEqual({ ok: false, code: "bound" });
    const bots = (count: number) => Array.from({ length: count }, (_, index) => ({
      name: `Bot ${index}`, source: "github:owner/repo", why: "Testing.",
    }));
    expect(parseSpaceTemplate(template({ suggested_bots: bots(20) })).ok).toBe(true);
    expect(parseSpaceTemplate(template({ suggested_bots: bots(21) })))
      .toEqual({ ok: false, code: "bound" });
    const packs = (count: number) => Array.from({ length: count }, (_, index) => `https://example.com/pack-${index}`);
    expect(parseSpaceTemplate(template({ sticker_packs: packs(20) })).ok).toBe(true);
    expect(parseSpaceTemplate(template({ sticker_packs: packs(21) })))
      .toEqual({ ok: false, code: "bound" });
    expect(parseSpaceTemplate(template({
      channels: [{ name: "general", kind: "text", topic: "t".repeat(1_025) }],
    }))).toEqual({ ok: false, code: "bound" });
    expect(parseSpaceTemplate(template({ welcome: "w".repeat(1_025) })))
      .toEqual({ ok: false, code: "bound" });
  });

  it("enforces names, references and forum tags", () => {
    expect(parseSpaceTemplate(template({ name: " " }))).toEqual({ ok: false, code: "name" });
    expect(parseSpaceTemplate(template({ name: "n".repeat(129) }))).toEqual({ ok: false, code: "name" });
    expect(parseSpaceTemplate(template({
      channels: [{ name: "general", kind: "text", category: "Missing" }],
    }))).toEqual({ ok: false, code: "reference" });
    expect(parseSpaceTemplate(template({
      roles: [{ name: "Mod" }],
      channels: [{ name: "general", kind: "text", private_to: ["Missing"] }],
    }))).toEqual({ ok: false, code: "reference" });
    expect(parseSpaceTemplate(template({
      roles: [{ name: "Mod" }],
      channels: [{ name: "general", kind: "text", private_to: ["Mod"], read_only_for: ["Mod"] }],
    }))).toEqual({ ok: false, code: "invalid" });
    expect(parseSpaceTemplate(template({
      robots: true,
      categories: [],
      channels: [{ name: "forum", kind: "forum", forum_tags: Array.from({ length: 21 }, (_, i) => `t${i}`) }],
      roles: [],
    }))).toEqual({ ok: false, code: "bound" });
    expect(parseSpaceTemplate(template({
      robots: true,
      categories: [],
      channels: [{ name: "text", kind: "text", forum_tags: ["tag"] }],
      roles: [],
    }))).toEqual({ ok: false, code: "invalid" });
    expect(parseSpaceTemplate(template({
      categories: [], roles: [],
      channels: [{ name: "general", kind: "text" }, { name: "general", kind: "voice" }],
    }))).toEqual({ ok: false, code: "duplicate" });
    expect(parseSpaceTemplate(template({ categories: ["Info", "Info"], channels: [] })))
      .toEqual({ ok: false, code: "duplicate" });
    expect(parseSpaceTemplate(template({ roles: [{ name: "Mod" }, { name: "Mod" }], channels: [] })))
      .toEqual({ ok: false, code: "duplicate" });
    expect(parseSpaceTemplate(template({
      categories: [], roles: [],
      channels: [{ name: "forum", kind: "forum", forum_tags: ["Tag", "Tag"] }],
    }))).toEqual({ ok: false, code: "duplicate" });
  });

  it("refuses bad icons and bad AutoMod or join guard values", () => {
    expect(parseSpaceTemplate(template({ icon: "data:image/png;base64,!!!!!!!!" })))
      .toEqual({ ok: false, code: "icon" });
    expect(parseSpaceTemplate(template({
      icon: "data:image/png;base64,aGVsbG8=",
    }))).toEqual({ ok: false, code: "icon" });
    expect(parseSpaceTemplate(template({
      icon: "data:image/svg+xml;base64,PHN2Zy8+",
    }))).toEqual({ ok: false, code: "icon" });
    const png = "iVBORw0KGgo" + "A".repeat(350_000);
    expect(parseSpaceTemplate(template({ icon: `data:image/png;base64,${png}` })))
      .toEqual({ ok: false, code: "icon" });
    expect(parseSpaceTemplate(template({ automod: { repeat_count: 2, repeat_window_seconds: 0 } })))
      .toEqual({ ok: false, code: "automod" });
    expect(parseSpaceTemplate(template({ join_guard: { max_joins: 5, per_minutes: 0 } })))
      .toEqual({ ok: false, code: "join_guard" });
    expect(parseSpaceTemplate(template({ automod: { link_domains: ["not a domain"] } })))
      .toEqual({ ok: false, code: "automod" });
    expect(parseSpaceTemplate(template({
      suggested_bots: [{ name: "Echo", source: "javascript:alert(1)", why: "Testing." }],
    }))).toEqual({ ok: false, code: "link" });
    expect(parseSpaceTemplate(template({ sticker_packs: ["https://"] })))
      .toEqual({ ok: false, code: "link" });
  });

  it("refuses control characters in every name and forum tag (C7)", () => {
    expect(parseSpaceTemplate(template({ name: "Clean\u0007Space" }))).toEqual({ ok: false, code: "name" });
    expect(parseSpaceTemplate(template({ roles: [{ name: "Mod\u0007" }], channels: [] })))
      .toEqual({ ok: false, code: "name" });
    expect(parseSpaceTemplate(template({ categories: ["Info\u0000"], channels: [] })))
      .toEqual({ ok: false, code: "name" });
    expect(parseSpaceTemplate(template({
      categories: [], channels: [{ name: "bad\u0000chan", kind: "text" }],
    }))).toEqual({ ok: false, code: "name" });
    expect(parseSpaceTemplate(template({
      categories: [], channels: [{ name: "forum", kind: "forum", forum_tags: ["bug\u0000"] }],
    }))).toEqual({ ok: false, code: "invalid" });
    expect(parseSpaceTemplate(template({
      roles: [{ name: "Mod" }],
      channels: [{ name: "general", kind: "text", private_to: ["Mod\u0085"] }],
    }))).toEqual({ ok: false, code: "name" });
  });

  it("refuses a role named @everyone (M11)", () => {
    for (const name of ["@everyone", "@Everyone"]) {
      expect(parseSpaceTemplate(template({ roles: [{ name, permissions: ["view_channel"] }], channels: [] })))
        .toEqual({ ok: false, code: "name" });
    }
  });

  it("reads only the listed AutoMod link modes, never an inherited key (H17)", () => {
    for (const link_mode of ["toString", "constructor", "__proto__", ["off"]]) {
      expect(parseSpaceTemplate(template({ automod: { link_mode } })), String(link_mode))
        .toEqual({ ok: false, code: "automod" });
    }
    expect(parseSpaceTemplate(template({ automod: { link_mode: "block_all" } })))
      .toMatchObject({ ok: true, plan: { automod: { linkMode: "blockAll" } } });
  });

  it("refuses an icon without a readable header or over the avatar bounds (H17)", () => {
    expect(parseSpaceTemplate(template({ icon: "data:image/png;base64,iVBORw0KGgo=" })))
      .toEqual({ ok: false, code: "icon" });
    const png = (width: number, height: number) => {
      const bytes = new Uint8Array(33);
      bytes.set([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]);
      const view = new DataView(bytes.buffer);
      view.setUint32(8, 13);
      bytes.set([0x49, 0x48, 0x44, 0x52], 12);
      view.setUint32(16, width);
      view.setUint32(20, height);
      return `data:image/png;base64,${btoa(String.fromCharCode(...bytes))}`;
    };
    expect(parseSpaceTemplate(template({ icon: png(64, 64) }))).toMatchObject({ ok: true });
    expect(parseSpaceTemplate(template({ icon: png(1025, 1) }))).toEqual({ ok: false, code: "icon" });
    expect(parseSpaceTemplate(template({ icon: png(0, 10) }))).toEqual({ ok: false, code: "icon" });
    // A small VP8X WebP whose canvas is 16383 x 16383.
    const webp = new Uint8Array(30);
    webp.set([0x52, 0x49, 0x46, 0x46], 0);
    webp.set([0x57, 0x45, 0x42, 0x50, 0x56, 0x50, 0x38, 0x58], 8);
    webp.set([0xfe, 0x3f, 0x00, 0xfe, 0x3f, 0x00], 24);
    expect(parseSpaceTemplate(template({
      icon: `data:image/webp;base64,${btoa(String.fromCharCode(...webp))}`,
    }))).toEqual({ ok: false, code: "icon" });
  });

  it("refuses an over-long template link before decoding it (L4)", () => {
    expect(decodeSpaceTemplateLink(`yappers-template:${"A".repeat(2_000_000)}`)).toBeNull();
    expect(decodeSpaceTemplateLink("yappers-template:")).toBeNull();
  });

  it("validates every bundled starter template", () => {
    const sources = builtinSpaceTemplateSources();
    expect(sources).toHaveLength(48);
    for (const { path, source } of sources) {
      const result = parseSpaceTemplate(JSON.stringify(source));
      expect(result, path).toMatchObject({ ok: true });
    }
  });

  it("keeps Fantasy RPG's onboarding to its own offerable roles in every language", () => {
    const found = builtinSpaceTemplateSources().filter(({ path }) => path.includes("/fantasy-rpg.json"));
    expect(found).toHaveLength(6);
    for (const { path, source } of found) {
      const result = parseSpaceTemplate(JSON.stringify(source));
      expect(result.ok, path).toBe(true);
      if (!result.ok) continue;
      const onboarding = result.plan.onboarding;
      expect(onboarding, path).not.toBeNull();
      if (onboarding === null) continue;
      expect(onboarding.rules.length, path).toBeGreaterThanOrEqual(4);
      const own = new Map(result.plan.roles.map((role) => [role.name, role]));
      for (const question of onboarding.questions) {
        expect(question.required, path).toBe(true);
        expect(question.multiple, path).toBe(false);
        for (const option of question.options) {
          expect(option.roles.length, path).toBe(1);
          for (const name of option.roles) {
            expect(own.get(name)?.permissions, `${path} ${name}`).toEqual([]);
          }
        }
      }
      expect(onboarding.questions.map((question) => question.options.length), path).toEqual([4, 5]);
    }
  });

  it("lets the Game Master write in Fantasy RPG's rules and lore in every language", () => {
    for (const { path, source } of builtinSpaceTemplateSources()) {
      if (!path.includes("/fantasy-rpg.json")) continue;
      const result = parseSpaceTemplate(JSON.stringify(source));
      expect(result.ok, path).toBe(true);
      if (!result.ok) continue;
      const master = result.plan.roles.find((role) => role.hoist);
      expect(master, path).toBeDefined();
      for (const channel of result.plan.channels.slice(0, 2)) {
        expect(channel.readOnlyFor, path).toEqual(["@everyone"]);
        expect(channel.writers, path).toEqual([master?.name]);
      }
    }
  });

  it("reads and writes a channel's writers, and refuses a bad writer list", () => {
    const channel = (over: Record<string, unknown>) => ({
      name: "rules", kind: "text", read_only_for: ["@everyone"], writers: ["Host"], ...over,
    });
    const code = (entry: Record<string, unknown>) => {
      const result = parseSpaceTemplate(template({ roles: [{ name: "Host" }, { name: "Other" }], channels: [entry], categories: [] }));
      return result.ok ? "ok" : result.code;
    };
    expect(code(channel({}))).toBe("ok");
    expect(code(channel({ writers: ["Nobody"] }))).toBe("reference");
    expect(code(channel({ read_only_for: [] }))).toBe("invalid");
    expect(code(channel({ read_only_for: ["Other"] }))).toBe("invalid");
    expect(code(channel({ read_only_for: ["@everyone", "Host"] }))).toBe("invalid");
    expect(code(channel({ private_to: ["Host"] }))).toBe("invalid");
    expect(code(channel({ writers: ["Host", "Host"] }))).toBe("duplicate");
    const parsed = parseSpaceTemplate(template({ roles: [{ name: "Host" }], channels: [channel({})], categories: [] }));
    expect(parsed.ok).toBe(true);
    if (!parsed.ok) return;
    expect(parsed.plan.channels[0].writers).toEqual(["Host"]);
    expect(parseSpaceTemplate(serializeSpaceTemplate(parsed.plan))).toEqual(parsed);
    expect(serializeSpaceTemplate({ ...parsed.plan, channels: [{ ...parsed.plan.channels[0], writers: [] }] })).not.toContain("writers");
  });

  it("keeps the same shape in every language", () => {
    const signature = (plan: SpaceTemplatePlan) => {
      const automod = plan.automod;
      return {
        categoryCount: plan.categories.length,
        roles: plan.roles.map((role) => ({
          color: role.color,
          hoist: role.hoist,
          permissions: role.permissions,
        })),
        channels: plan.channels.map((channel) => ({
          kind: channel.kind,
          category: channel.category === null ? null : plan.categories.indexOf(channel.category),
          slowMode: channel.slowMode,
          forumTags: channel.forumTags.length,
          readOnly: channel.readOnlyFor.map((name) =>
            name === "@everyone" ? "@everyone" : plan.roles.findIndex((role) => role.name === name)),
          privateTo: channel.privateTo.map((name) =>
            plan.roles.findIndex((role) => role.name === name)),
          hasTopic: channel.topic !== null,
        })),
        welcome: plan.welcome !== null,
        automod: automod === null ? null : {
          linkMode: automod.linkMode,
          linkAction: automod.linkAction,
          linkExemptRole: automod.linkExemptRole === null ? null
            : plan.roles.findIndex((role) => role.name === automod.linkExemptRole),
          mentionLimit: automod.mentionLimit,
          repeatCount: automod.repeatCount,
          repeatWindowSeconds: automod.repeatWindowSeconds,
          rateCount: automod.rateCount,
          exemptRoles: automod.exemptRoles.map((name) =>
            plan.roles.findIndex((role) => role.name === name)),
        },
        joinGuard: plan.joinGuard,
      };
    };
    for (const id of BUILTIN_TEMPLATE_IDS) {
      const english = signature(builtinSpaceTemplate("en", id));
      for (const locale of ["tr", "de", "es", "fr", "pt-BR"]) {
        expect(signature(builtinSpaceTemplate(locale, id)), `${locale}/${id}`).toEqual(english);
      }
    }
  });

  it("creates no custom roles and no role-scoped access or AutoMod", () => {
    for (const { path, source } of builtinSpaceTemplateSources()) {
      // Fantasy RPG is built on its race, class and Game Master roles (its
      // onboarding offers them); its own tests below cover it.
      if (path.includes("/fantasy-rpg.json")) continue;
      const result = parseSpaceTemplate(JSON.stringify(source));
      expect(result.ok, path).toBe(true);
      if (!result.ok) continue;
      expect(result.plan.roles, path).toEqual([]);
      expect(result.plan.automod?.linkExemptRole ?? null, path).toBeNull();
      expect(result.plan.automod?.exemptRoles ?? [], path).toEqual([]);
      for (const channel of result.plan.channels) {
        expect(channel.privateTo, `${path}/${channel.name}`).toEqual([]);
        expect(
          channel.readOnlyFor.filter((name) => name !== "@everyone"),
          `${path}/${channel.name}`,
        ).toEqual([]);
      }
    }
  });

  it("topics every text channel and keeps a welcome line", () => {
    for (const { path, source } of builtinSpaceTemplateSources()) {
      const result = parseSpaceTemplate(JSON.stringify(source));
      if (!result.ok) continue;
      // Fantasy RPG welcomes through its onboarding instead.
      if (path.includes("/fantasy-rpg.json")) expect(result.plan.onboarding, path).not.toBeNull();
      else expect(result.plan.welcome, path).not.toBeNull();
      for (const channel of result.plan.channels) {
        if (channel.kind === "voice") continue;
        expect(channel.topic, `${path}/${channel.name}`).not.toBeNull();
      }
    }
  });

  it("keeps Community's welcome read-only in every language", () => {
    for (const { path, source } of builtinSpaceTemplateSources()) {
      if (!path.includes("/community.json")) continue;
      const result = parseSpaceTemplate(JSON.stringify(source));
      expect(result.ok, path).toBe(true);
      if (!result.ok) continue;
      expect(result.plan.channels[0]).toMatchObject({ kind: "text", readOnlyFor: ["@everyone"] });
      expect(result.plan.channels[0].name.length).toBeGreaterThan(0);
    }
  });
});
