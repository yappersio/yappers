// The one applier: build the Space from a plan through the blueprint command
// (roles, categories, channels, access and overrides), then apply the parts
// that have their own ordinary calls: icon, slow modes, forum tags, AutoMod,
// join guard, onboarding and welcome. The icon is decoded before the Space is made, so a
// broken image creates nothing. Every post-step is best effort; the Space
// opens and the dialog names what could not be added.

import { scopedSetAutomod } from "../../bridge/scopedAutoModBridge";
import { scopedSetJoinGuard } from "../../bridge/scopedModerationBridge";
import { scopedSetSpaceOnboarding } from "../../bridge/scopedOnboardingBridge";
import type { ScopedRoleSummary } from "../../bridge/scopedRolesBridge";
import { scopedSpaceRoles } from "../../bridge/scopedRolesBridge";
import { commandErrorCode } from "../../bridge/scopedValidation";
import { scopedSetForumTags } from "../../bridge/scopedThreadsBridge";
import { scopedCreateSpaceFromTemplatePlan } from "../../bridge/spaceTemplatesBridge";
import { setScopedSpaceAvatarAction } from "../scopedSpaces/scopedAvatarActions";
import { setScopedSlowModeAction, updateScopedChannelAction } from "../scopedSpaces/scopedSpaceManageActions";
import { fetchScopedSpaceChannels, fetchScopedSpaceList } from "../scopedSpaces/scopedSpaceQueries";
import { scopedChannelsKey } from "../scopedSpaces/scopedSpaceQueryRuntime";
import { scopedSpaceQueryStore } from "../scopedSpaces/scopedSpaceQueryStore";

import type { SpaceTemplatePlan } from "./format";
import { iconAvatarBase64 } from "./icon";

export interface SpaceTemplateApplyResult {
  ok: true;
  spaceId: string;
  /** Parts the build or a later step could not add. */
  missing: string[];
}

export type SpaceTemplateApplyFailure = { ok: false; errorCode: string };

function roleIdOf(roles: readonly ScopedRoleSummary[], name: string | null): string | null {
  return name === null ? null : roles.find((role) => role.name === name)?.roleId ?? null;
}

/**
 * Creates the Space and applies `plan`; `name` is what the import's name field
 * holds. `icon` is an optional icon the person picked over the template's.
 */
export async function createSpaceFromTemplatePlan(
  plan: SpaceTemplatePlan,
  name: string,
  icon: SpaceTemplatePlan["icon"] = null,
): Promise<SpaceTemplateApplyResult | SpaceTemplateApplyFailure> {
  const chosenIcon = icon ?? plan.icon;
  const iconBase64 = chosenIcon === null ? null : await iconAvatarBase64(chosenIcon);
  if (chosenIcon !== null && iconBase64 === null) return { ok: false, errorCode: "scoped_invalid_input" };
  let created;
  try {
    created = await scopedCreateSpaceFromTemplatePlan({ ...plan, name: name.trim() });
  } catch (error) {
    return { ok: false, errorCode: commandErrorCode(error) };
  }
  const spaceId = created.spaceId;
  const missing: string[] = created.missing.map((part) =>
    part.name === null ? part.part : `${part.part}: ${part.name}`);

  await fetchScopedSpaceList(scopedSpaceQueryStore).catch(() => undefined);
  try {
    await fetchScopedSpaceChannels(scopedSpaceQueryStore, spaceId);
  } catch {
    missing.push("channels");
  }
  const roles = await scopedSpaceRoles(spaceId).then((response) => response.roles).catch(() => []);

  if (iconBase64 !== null) {
    try {
      const applied = await setScopedSpaceAvatarAction(scopedSpaceQueryStore, spaceId, iconBase64);
      if (!applied.ok) missing.push("icon");
    } catch {
      missing.push("icon");
    }
  }

  if (plan.automod !== null) {
    const rule = {
      linkMode: plan.automod.linkMode,
      linkAction: plan.automod.linkAction,
      linkExemptRole: roleIdOf(roles, plan.automod.linkExemptRole),
      linkDomains: plan.automod.linkDomains,
      mentionLimit: plan.automod.mentionLimit,
      mentionAction: plan.automod.mentionAction,
      repeatCount: plan.automod.repeatCount,
      repeatWindowSeconds: plan.automod.repeatWindowSeconds,
      rateCount: plan.automod.rateCount,
      exemptRoles: plan.automod.exemptRoles.flatMap((role) => {
        const id = roleIdOf(roles, role);
        return id === null ? [] : [id];
      }),
    };
    try {
      await scopedSetAutomod(spaceId, rule);
    } catch {
      missing.push("automod");
    }
  }

  if (plan.joinGuard !== null) {
    try {
      await scopedSetJoinGuard(
        spaceId,
        plan.joinGuard.lockdown,
        plan.joinGuard.maxJoins,
        plan.joinGuard.perMinutes,
      );
    } catch {
      missing.push("join_guard");
    }
  }

  if (plan.onboarding !== null) {
    // An answer's roles are the ones just made; a name that did not come out is left off its answer.
    const unresolved: string[] = [];
    const draft = {
      enabled: true,
      welcome: plan.onboarding.welcome,
      rules: plan.onboarding.rules,
      questions: plan.onboarding.questions.map((question) => ({
        title: question.title,
        multiple: question.multiple,
        required: question.required,
        options: question.options.map((option) => ({
          label: option.label,
          roleIds: option.roles.flatMap((role) => {
            const id = roleIdOf(roles, role);
            if (id === null) unresolved.push(role);
            return id === null ? [] : [id];
          }),
        })),
      })),
      askEveryoneAgain: false,
    };
    try {
      await scopedSetSpaceOnboarding(spaceId, draft);
      for (const role of new Set(unresolved)) missing.push(`onboarding: ${role}`);
    } catch {
      missing.push("onboarding");
    }
  }

  const channelsEntry = scopedSpaceQueryStore.getState().entries[scopedChannelsKey(spaceId)];
  const channels = channelsEntry?.kind === "channels" ? channelsEntry.channels : [];
  const byName = new Map(channels.map((channel) => [channel.name, channel]));

  for (const channelPlan of plan.channels) {
    const channel = byName.get(channelPlan.name);
    if (channel === undefined) continue;
    if (channelPlan.slowMode > 0) {
      const applied = await setScopedSlowModeAction(spaceId, channel.channelId, channelPlan.slowMode);
      if (!applied.ok) missing.push(`slow_mode: ${channelPlan.name}`);
    }
    if (channelPlan.forumTags.length > 0 && channelPlan.kind === "forum") {
      try {
        await scopedSetForumTags(spaceId, channel.channelId, {
          tags: channelPlan.forumTags.map((tag, index) => ({ id: index + 1, name: tag, emoji: null })),
          requireTag: false,
        });
      } catch {
        missing.push(`forum_tags: ${channelPlan.name}`);
      }
    }
  }

  if (plan.welcome !== null && plan.welcome.length > 0) {
    const firstText = plan.channels.find((channel) => channel.kind === "text");
    const target = firstText === undefined ? undefined : byName.get(firstText.name);
    if (target !== undefined && firstText?.topic === null) {
      try {
        const applied = await updateScopedChannelAction(scopedSpaceQueryStore, spaceId, target.channelId, {
          topic: plan.welcome,
        });
        if (!applied.ok) missing.push("welcome");
      } catch {
        missing.push("welcome");
      }
    }
  }

  return { ok: true, spaceId, missing };
}
