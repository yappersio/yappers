import { describe, expect, it } from "vitest";

import type { ScopedChannelAccessGrant } from "../../bridge/scopedChannelAccessBridge";
import type { ScopedRoleSummary } from "../../bridge/scopedRolesBridge";
import type { ScopedChannelSummary } from "../../bridge/scopedSpacesBridge";

import {
  buildSpaceTemplate,
  spaceTemplateSkippedChannels,
  type SpaceTemplateExportOptions,
  type SpaceTemplateExportSource,
} from "./exportSpaceTemplate";

const role: ScopedRoleSummary = {
  roleId: "role-1",
  name: "Host",
  color: 0xc9a227,
  badge: null,
  hoist: true,
  permissions: ["send_message", "view_channel"],
  memberCount: 1,
};

const channel = (
  channelId: string,
  name: string,
  channelType: ScopedChannelSummary["channelType"],
  topic: string | null = null,
): ScopedChannelSummary => ({
  channelId,
  name,
  mode: "read_write",
  channelType,
  isPrivate: false,
  unreadCount: 0,
  categoryId: null,
  topic,
  icon: null,
  pinnedCount: 0,
  removedMemberMayRead: false,
});

const options: SpaceTemplateExportOptions = {
  roles: true,
  automod: true,
  joinGuard: true,
  welcome: true,
  onboarding: true,
  icon: true,
  suggestedBots: true,
};

function source(overrides: Partial<SpaceTemplateExportSource> = {}): SpaceTemplateExportSource {
  return {
    name: "Book club",
    locale: "en",
    categories: [],
    channels: [
      channel("c1", "welcome", "text", "Start here."),
      channel("c2", "general", "text"),
      channel("c3", "staff", "voice"),
      channel("c4", "app", "app"),
    ],
    roles: [role],
    access: {
      c1: [{ grantId: "g1", grantee: { kind: "everyone" }, mode: "read_only" }],
      c2: [{ grantId: "g2", grantee: { kind: "everyone" }, mode: "read_write" },
        { grantId: "g3", grantee: { kind: "role", roleId: "role-1" }, mode: "read_only" }],
      c3: [{ grantId: "g4", grantee: { kind: "role", roleId: "role-1" }, mode: "read_write" }],
      c4: [],
    },
    slowModeSeconds: { c2: 60 },
    forumTags: {},
    automod: {
      linkMode: "off", linkAction: "hold", linkExemptRole: "role-1",
      linkDomains: [], mentionLimit: 0, mentionAction: "hold",
      repeatCount: 0, repeatWindowSeconds: 0, rateCount: 0, exemptRoles: ["role-1"],
    },
    joinGuard: { lockdown: true, maxJoins: 0, perMinutes: 0 },
    icon: { mediaType: "image/png", base64: "png" },
    welcome: "Start here.",
    onboarding: null,
    suggestedBots: [{ name: "Echo", source: "github:owner/repo", why: "Testing." }],
    stickerPacks: ["https://example.com/pack"],
    ...overrides,
  };
}

describe("Save as template", () => {
  it("exports channels, categories, access, roles, AutoMod and the welcome", () => {
    const plan = buildSpaceTemplate(source(), options);
    expect(plan.name).toBe("Book club");
    expect(plan.channels.map((entry) => entry.name)).toEqual(["welcome", "general", "staff"]);
    expect(plan.channels[0]).toMatchObject({ readOnlyFor: ["@everyone"], topic: null });
    expect(plan.channels[1]).toMatchObject({ readOnlyFor: ["Host"], slowMode: 60 });
    expect(plan.channels[2]).toMatchObject({ privateTo: ["Host"], kind: "voice" });
    expect(plan.roles).toEqual([{
      name: "Host", color: 0xc9a227, permissions: ["send_message", "view_channel"], hoist: true,
    }]);
    expect(plan.automod?.linkExemptRole).toBe("Host");
    expect(plan.automod?.exemptRoles).toEqual(["Host"]);
    expect(plan.joinGuard).toEqual({ lockdown: true, maxJoins: 0, perMinutes: 0 });
    expect(plan.welcome).toBe("Start here.");
    expect(plan.icon).toEqual({ mediaType: "image/png", base64: "png" });
    expect(plan.suggestedBots).toHaveLength(1);
    expect(plan.stickerPacks).toEqual(["https://example.com/pack"]);
  });

  it("strips roles and role references when roles are not included", () => {
    const plan = buildSpaceTemplate(source(), { ...options, roles: false });
    expect(plan.roles).toEqual([]);
    expect(plan.channels.map((entry) => entry.name)).toEqual(["welcome", "general"]);
    expect(plan.channels[1].readOnlyFor).toEqual([]);
    expect(plan.channels.every((entry) => entry.privateTo.length === 0)).toBe(true);
    expect(plan.automod?.linkExemptRole).toBeNull();
    expect(plan.automod?.exemptRoles).toEqual([]);
  });

  it("drops the optional parts the person turned off", () => {
    const plan = buildSpaceTemplate(source(), {
      roles: true, automod: false, joinGuard: false, welcome: false, onboarding: false, icon: false,
      suggestedBots: false,
    });
    expect(plan.automod).toBeNull();
    expect(plan.joinGuard).toBeNull();
    expect(plan.icon).toBeNull();
    expect(plan.welcome).toBeNull();
    expect(plan.channels[0].topic).toBe("Start here.");
    expect(plan.suggestedBots).toEqual([]);
  });

  it("exports the onboarding with role names, and drops the roles when roles are left out", () => {
    const onboarding = {
      operationId: "op-1",
      enabled: true,
      requiredVersion: 2,
      appliesFromMs: 1,
      welcome: "Hello",
      rules: ["Be kind"],
      questions: [{
        title: "Pick",
        multiple: false,
        required: true,
        options: [{ label: "Host", roleIds: ["role-1", "role-gone"] }, { label: "None", roleIds: [] }],
      }],
    };
    const plan = buildSpaceTemplate(source({ onboarding }), options);
    expect(plan.onboarding).toEqual({
      welcome: "Hello",
      rules: ["Be kind"],
      questions: [{
        title: "Pick",
        multiple: false,
        required: true,
        options: [{ label: "Host", roles: ["Host"] }, { label: "None", roles: [] }],
      }],
    });
    const bare = buildSpaceTemplate(source({ onboarding }), { ...options, roles: false });
    expect(bare.onboarding?.questions[0].options[0].roles).toEqual([]);
    expect(buildSpaceTemplate(source({ onboarding }), { ...options, onboarding: false }).onboarding).toBeNull();
    expect(buildSpaceTemplate(source(), options).onboarding).toBeNull();
  });

  it("exports a role with write access beside an everyone read-only grant as a writer", () => {
    const base = source();
    const grants: ScopedChannelAccessGrant[] = [
      { grantId: "g1", grantee: { kind: "everyone" }, mode: "read_only" },
      { grantId: "g2", grantee: { kind: "role", roleId: "role-1" }, mode: "read_write" },
    ];
    const plan = buildSpaceTemplate(source({ access: { ...base.access, c1: grants } }), options);
    expect(plan.channels[0]).toMatchObject({ readOnlyFor: ["@everyone"], writers: ["Host"], privateTo: [] });
    const bare = buildSpaceTemplate(source({ access: { ...base.access, c1: grants } }), { ...options, roles: false });
    expect(bare.channels[0].writers).toEqual([]);
  });

  it("keeps a private channel's read-only roles as readers", () => {
    const grants: ScopedChannelAccessGrant[] = [
      { grantId: "g1", grantee: { kind: "role", roleId: "role-1" }, mode: "read_write" },
      { grantId: "g2", grantee: { kind: "role", roleId: "role-2" }, mode: "read_only" },
    ];
    const reader: ScopedRoleSummary = { ...role, roleId: "role-2", name: "Reader" };
    const base = source();
    const plan = buildSpaceTemplate(
      source({ roles: [role, reader], access: { ...base.access, c3: grants } }),
      options,
    );
    expect(plan.channels[2]).toMatchObject({ privateTo: ["Host"], readOnlyFor: ["Reader"] });
  });

  it("skips a private channel with no role writer and counts it", () => {
    const member: ScopedChannelAccessGrant[] = [
      { grantId: "g1", grantee: { kind: "member", accountId: "account-1", membershipOperationId: "op-1" }, mode: "read_write" },
    ];
    const base = source();
    const withMember = source({ access: { ...base.access, c3: member } });
    const plan = buildSpaceTemplate(withMember, options);
    expect(plan.channels.map((entry) => entry.name)).toEqual(["welcome", "general"]);
    expect(spaceTemplateSkippedChannels(withMember, options)).toEqual({
      appRooms: 1,
      privateRooms: 1,
    });
  });

  it("never exports a private channel as open when roles are left out", () => {
    const plan = buildSpaceTemplate(source(), { ...options, roles: false });
    expect(plan.channels.map((entry) => entry.name)).toEqual(["welcome", "general"]);
    expect(plan.channels.every((entry) => entry.privateTo.length === 0)).toBe(true);
    expect(spaceTemplateSkippedChannels(source(), { ...options, roles: false })).toEqual({
      appRooms: 1,
      privateRooms: 1,
    });
  });
});
