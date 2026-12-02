// Turns a Space's current channels, roles, access, AutoMod, join guard,
// icon and welcome into a v1 plan. The dialog's switches decide which parts
// are included; role-based channel access is kept only while roles are kept.

import type { ScopedChannelAccessGrant } from "../../bridge/scopedChannelAccessBridge";
import { scopedChannelAccess } from "../../bridge/scopedChannelAccessBridge";
import { scopedAutomod } from "../../bridge/scopedAutoModBridge";
import type { ScopedAutoModRule } from "../../bridge/scopedAutoModBridge";
import type { ScopedSpaceAvatarImage } from "../../bridge/scopedAvatarBridge";
import { scopedSpaceAvatarImage } from "../../bridge/scopedAvatarBridge";
import { scopedSpaceModeration, scopedSendPacing } from "../../bridge/scopedModerationBridge";
import type { ScopedOnboarding } from "../../bridge/scopedOnboardingBridge";
import { scopedSpaceOnboarding } from "../../bridge/scopedOnboardingBridge";
import type { ScopedRoleSummary } from "../../bridge/scopedRolesBridge";
import { scopedSpaceRoles } from "../../bridge/scopedRolesBridge";
import type {
  ScopedCategorySummary,
  ScopedChannelSummary,
} from "../../bridge/scopedSpacesBridge";
import { scopedSpaceChannels } from "../../bridge/scopedSpacesBridge";
import { scopedForumTags } from "../../bridge/scopedThreadsBridge";

import type {
  SpaceTemplateAutoMod,
  SpaceTemplateBot,
  SpaceTemplateChannel,
  SpaceTemplateIcon,
  SpaceTemplateJoinGuard,
  SpaceTemplateOnboarding,
  SpaceTemplatePlan,
  SpaceTemplateRole,
} from "./format";
import { iconFromAvatar } from "./icon";

export interface SpaceTemplateExportSource {
  name: string;
  locale: string;
  categories: ScopedCategorySummary[];
  channels: ScopedChannelSummary[];
  roles: ScopedRoleSummary[];
  access: Readonly<Record<string, ScopedChannelAccessGrant[]>>;
  slowModeSeconds: Readonly<Record<string, number>>;
  forumTags: Readonly<Record<string, string[]>>;
  automod: ScopedAutoModRule | null;
  joinGuard: SpaceTemplateJoinGuard | null;
  icon: SpaceTemplateIcon | null;
  welcome: string | null;
  /** The Space's onboarding while it is on; `null` when it has none or it is off. */
  onboarding: ScopedOnboarding | null;
  suggestedBots: SpaceTemplateBot[];
  stickerPacks: string[];
}

export interface SpaceTemplateExportOptions {
  roles: boolean;
  automod: boolean;
  joinGuard: boolean;
  welcome: boolean;
  onboarding: boolean;
  icon: boolean;
  suggestedBots: boolean;
}

export interface SpaceTemplateExportAvailability {
  roles: boolean;
  automod: boolean;
  joinGuard: boolean;
  icon: boolean;
  welcome: boolean;
  onboarding: boolean;
  /** App rooms cannot be expressed in v1. */
  appRooms: number;
}

/**
 * A private channel is representable only through the role grants that open
 * it, so it leaves the template when roles do, and one opened only to
 * individual members has no v1 shape at all. Such a channel is skipped, never
 * exported as open.
 */
function channelIncluded(
  channel: ScopedChannelSummary,
  source: SpaceTemplateExportSource,
  options: SpaceTemplateExportOptions,
): boolean {
  if (channel.channelType === "app") return false;
  const grants = source.access[channel.channelId] ?? [];
  if (grants.some((grant) => grant.grantee.kind === "everyone")) return true;
  return options.roles && grants.some(
    (grant) => grant.grantee.kind === "role" && grant.mode === "read_write",
  );
}

/** The channels a template leaves out: app rooms, and private ones no role grant opens. */
export function spaceTemplateSkippedChannels(
  source: SpaceTemplateExportSource,
  options: SpaceTemplateExportOptions,
): { appRooms: number; privateRooms: number } {
  const appRooms = source.channels.filter((channel) => channel.channelType === "app").length;
  const privateRooms = source.channels.filter(
    (channel) => channel.channelType !== "app" && !channelIncluded(channel, source, options),
  ).length;
  return { appRooms, privateRooms };
}

export const TEMPLATE_EXPORT_DEFAULT_OPTIONS: SpaceTemplateExportOptions = {
  roles: true,
  automod: true,
  joinGuard: true,
  welcome: true,
  onboarding: true,
  icon: true,
  suggestedBots: true,
};

function roleName(roleId: string, roles: readonly ScopedRoleSummary[]): string | null {
  return roles.find((role) => role.roleId === roleId)?.name ?? null;
}

function grantRoles(
  grants: readonly ScopedChannelAccessGrant[],
  roles: readonly ScopedRoleSummary[],
  mode: "read_write" | "read_only",
): string[] {
  const names: string[] = [];
  for (const grant of grants) {
    if (grant.grantee.kind !== "role" || grant.mode !== mode) continue;
    const name = roleName(grant.grantee.roleId, roles);
    if (name !== null && !names.includes(name)) names.push(name);
  }
  return names;
}

function exportChannel(
  channel: ScopedChannelSummary,
  source: SpaceTemplateExportSource,
  options: SpaceTemplateExportOptions,
  welcomeChannelId: string | null,
): SpaceTemplateChannel | null {
  if (channel.channelType === "app") return null;
  const grants = source.access[channel.channelId] ?? [];
  const everyone = grants.find((grant) => grant.grantee.kind === "everyone");
  const readWriteRoles = options.roles ? grantRoles(grants, source.roles, "read_write") : [];
  const readOnlyRoles = options.roles ? grantRoles(grants, source.roles, "read_only") : [];
  const readOnlyFor = everyone?.mode === "read_only"
    ? ["@everyone", ...readOnlyRoles]
    : everyone === undefined
      ? readOnlyRoles
      : [...readOnlyRoles];
  const privateTo = everyone === undefined ? readWriteRoles : [];
  // A role with write access beside an everyone read-only grant is a writer.
  const writers = everyone?.mode === "read_only" ? readWriteRoles : [];
  return {
    name: channel.name,
    kind: channel.channelType === "voice" ? "voice" : channel.channelType === "forum" ? "forum" : "text",
    category: source.categories.find((category) => category.categoryId === channel.categoryId)?.name ?? null,
    topic: channel.channelId === welcomeChannelId && options.welcome ? null : channel.topic,
    slowMode: source.slowModeSeconds[channel.channelId] ?? 0,
    forumTags: channel.channelType === "forum" ? (source.forumTags[channel.channelId] ?? []) : [],
    readOnlyFor,
    writers,
    privateTo,
  };
}

function exportRoles(source: SpaceTemplateExportSource): SpaceTemplateRole[] {
  return source.roles.map((role) => ({
    name: role.name,
    color: role.color,
    permissions: role.permissions,
    hoist: role.hoist,
  }));
}

function exportAutoMod(
  automod: ScopedAutoModRule,
  roles: readonly ScopedRoleSummary[],
  keepRoles: boolean,
): SpaceTemplateAutoMod {
  const exempt = keepRoles
    ? automod.exemptRoles.flatMap((roleId) => {
        const name = roleName(roleId, roles);
        return name === null ? [] : [name];
      })
    : [];
  return {
    linkMode: automod.linkMode,
    linkAction: automod.linkAction,
    linkExemptRole: keepRoles && automod.linkExemptRole !== null
      ? roleName(automod.linkExemptRole, roles)
      : null,
    linkDomains: automod.linkDomains,
    mentionLimit: automod.mentionLimit,
    mentionAction: automod.mentionAction,
    repeatCount: automod.repeatCount,
    repeatWindowSeconds: automod.repeatWindowSeconds,
    rateCount: automod.rateCount,
    exemptRoles: exempt,
  };
}

/**
 * The onboarding with role names in place of role ids. A role the template does not carry (roles
 * left out, or one the Space no longer has) is dropped from its answer.
 */
function exportOnboarding(
  onboarding: ScopedOnboarding,
  roles: readonly ScopedRoleSummary[],
  keepRoles: boolean,
): SpaceTemplateOnboarding {
  return {
    welcome: onboarding.welcome,
    rules: onboarding.rules,
    questions: onboarding.questions.map((question) => ({
      title: question.title,
      multiple: question.multiple,
      required: question.required,
      options: question.options.map((option) => ({
        label: option.label,
        roles: keepRoles
          ? option.roleIds.flatMap((roleId) => {
              const name = roleName(roleId, roles);
              return name === null ? [] : [name];
            })
          : [],
      })),
    })),
  };
}

/** The plan the save dialog writes, from the current Space and the chosen parts. */
export function buildSpaceTemplate(
  source: SpaceTemplateExportSource,
  options: SpaceTemplateExportOptions,
): SpaceTemplatePlan {
  const exportedChannels = source.channels.filter((channel) => channelIncluded(channel, source, options));
  const firstText = exportedChannels.find((channel) => channel.channelType === "text") ?? null;
  const welcome = options.welcome ? source.welcome : null;
  const welcomeChannelId = welcome === null ? null : firstText?.channelId ?? null;
  return {
    name: source.name,
    description: "",
    locale: source.locale,
    icon: options.icon ? source.icon : null,
    accent: null,
    categories: source.categories.map((category) => category.name),
    channels: exportedChannels.flatMap((channel) => {
      const exported = exportChannel(channel, source, options, welcomeChannelId);
      return exported === null ? [] : [exported];
    }),
    roles: options.roles ? exportRoles(source) : [],
    automod: options.automod && source.automod !== null
      ? exportAutoMod(source.automod, source.roles, options.roles)
      : null,
    joinGuard: options.joinGuard ? source.joinGuard : null,
    welcome,
    onboarding: options.onboarding && source.onboarding !== null
      ? exportOnboarding(source.onboarding, source.roles, options.roles)
      : null,
    suggestedBots: options.suggestedBots ? source.suggestedBots : [],
    stickerPacks: source.stickerPacks,
  };
}

export interface LoadedSpaceTemplateSource {
  source: SpaceTemplateExportSource;
  availability: SpaceTemplateExportAvailability;
}

/**
 * Reads what the save dialog previews. Optional parts that fail are left out
 * and marked unavailable; channels, the Space name and the categories are
 * required.
 */
export async function loadSpaceTemplateSource(
  spaceId: string,
  spaceName: string,
  locale: string,
): Promise<LoadedSpaceTemplateSource> {
  const channels = await scopedSpaceChannels(spaceId);
  const rolesPromise = scopedSpaceRoles(spaceId);
  const automodPromise = scopedAutomod(spaceId);
  const moderationPromise = scopedSpaceModeration(spaceId);
  const avatarPromise = scopedSpaceAvatarImage(spaceId);
  const onboardingPromise = scopedSpaceOnboarding(spaceId);
  const [roles, automod, moderation, avatar, onboardingStatus] = await Promise.allSettled([
    rolesPromise, automodPromise, moderationPromise, avatarPromise, onboardingPromise,
  ]);
  const onboarding = onboardingStatus.status === "fulfilled" && onboardingStatus.value.onboarding?.enabled === true
    ? onboardingStatus.value.onboarding
    : null;
  const roleList = roles.status === "fulfilled" ? roles.value.roles : [];
  const accessEntries = await Promise.all(channels.channels.map(async (channel) => {
    try {
      return [channel.channelId, (await scopedChannelAccess(spaceId, channel.channelId)).grants] as const;
    } catch {
      return [channel.channelId, []] as const;
    }
  }));
  const pacingEntries = await Promise.all(channels.channels.map(async (channel) => {
    try {
      return [channel.channelId, (await scopedSendPacing(spaceId, channel.channelId)).slowModeSeconds] as const;
    } catch {
      return [channel.channelId, 0] as const;
    }
  }));
  const forumEntries = await Promise.all(channels.channels.map(async (channel) => {
    if (channel.channelType !== "forum") return [channel.channelId, []] as const;
    try {
      return [channel.channelId, (await scopedForumTags(spaceId, channel.channelId)).tags.map((tag) => tag.name)] as const;
    } catch {
      return [channel.channelId, []] as const;
    }
  }));
  const firstText = channels.channels.find((channel) => channel.channelType === "text") ?? null;
  const icon = avatar.status === "fulfilled" ? await iconFromAvatar(avatar.value.image) : null;
  const source: SpaceTemplateExportSource = {
    name: spaceName,
    locale,
    categories: channels.categories,
    channels: channels.channels,
    roles: roleList,
    access: Object.fromEntries(accessEntries),
    slowModeSeconds: Object.fromEntries(pacingEntries),
    forumTags: Object.fromEntries(forumEntries),
    automod: automod.status === "fulfilled" ? automod.value : null,
    joinGuard: moderation.status === "fulfilled"
      ? {
          lockdown: moderation.value.lockdown,
          maxJoins: moderation.value.joinMaxJoins,
          perMinutes: moderation.value.joinPerMinutes,
        }
      : null,
    icon,
    welcome: firstText?.topic ?? null,
    onboarding,
    suggestedBots: [],
    stickerPacks: [],
  };
  return {
    source,
    availability: {
      roles: roles.status === "fulfilled",
      automod: automod.status === "fulfilled",
      joinGuard: moderation.status === "fulfilled",
      icon: icon !== null,
      welcome: source.welcome !== null,
      onboarding: onboarding !== null,
      appRooms: channels.channels.filter((channel) => channel.channelType === "app").length,
    },
  };
}

/** A test seam: the avatar image type the loader reads. */
export type SpaceTemplateAvatarSource = ScopedSpaceAvatarImage;
