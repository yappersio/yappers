// Writes a plan back into the published v1 JSON, and turns a small template
// into the `yappers-template:` link (or back). The link is decoded locally;
// only an https/GitHub link is fetched, by the host's safe fetcher.

import type {
  SpaceTemplateAutoMod,
  SpaceTemplateIcon,
  SpaceTemplatePlan,
} from "./format";
import {
  SPACE_TEMPLATE_FORMAT,
  SPACE_TEMPLATE_LINK_MAX_JSON_BYTES,
  SPACE_TEMPLATE_VERSION,
} from "./format";

function hexColor(color: number | null): string | null {
  return color === null ? null : `#${color.toString(16).padStart(6, "0")}`;
}

export function iconDataUrl(icon: SpaceTemplateIcon): string {
  return `data:${icon.mediaType};base64,${icon.base64}`;
}

function automationJson(automod: SpaceTemplateAutoMod): Record<string, unknown> {
  return {
    link_mode: automod.linkMode === "blockAll" ? "block_all" : automod.linkMode,
    link_action: automod.linkAction,
    link_exempt_role: automod.linkExemptRole,
    link_domains: automod.linkDomains,
    mention_limit: automod.mentionLimit,
    mention_action: automod.mentionAction,
    repeat_count: automod.repeatCount,
    repeat_window_seconds: automod.repeatWindowSeconds,
    rate_count: automod.rateCount,
    exempt_roles: automod.exemptRoles,
  };
}

/** The plan as the published JSON shape (stable key order). */
export function spaceTemplateDocument(plan: SpaceTemplatePlan): Record<string, unknown> {
  return {
    format: SPACE_TEMPLATE_FORMAT,
    version: SPACE_TEMPLATE_VERSION,
    name: plan.name,
    description: plan.description,
    ...(plan.locale === "en" ? {} : { locale: plan.locale }),
    ...(plan.icon === null ? {} : { icon: iconDataUrl(plan.icon) }),
    ...(plan.accent === null ? {} : { accent: plan.accent }),
    categories: plan.categories,
    channels: plan.channels.map((channel) => ({
      name: channel.name,
      kind: channel.kind,
      ...(channel.category === null ? {} : { category: channel.category }),
      ...(channel.topic === null ? {} : { topic: channel.topic }),
      ...(channel.slowMode === 0 ? {} : { slow_mode: channel.slowMode }),
      ...(channel.forumTags.length === 0 ? {} : { forum_tags: channel.forumTags }),
      ...(channel.readOnlyFor.length === 0 ? {} : { read_only_for: channel.readOnlyFor }),
      ...(channel.writers.length === 0 ? {} : { writers: channel.writers }),
      ...(channel.privateTo.length === 0 ? {} : { private_to: channel.privateTo }),
    })),
    roles: plan.roles.map((role) => ({
      name: role.name,
      ...(role.color === null ? {} : { color: hexColor(role.color) }),
      permissions: role.permissions,
      ...(role.hoist ? { hoist: true } : {}),
    })),
    ...(plan.automod === null ? {} : { automod: automationJson(plan.automod) }),
    ...(plan.joinGuard === null
      ? {}
      : {
          join_guard: {
            lockdown: plan.joinGuard.lockdown,
            max_joins: plan.joinGuard.maxJoins,
            per_minutes: plan.joinGuard.perMinutes,
          },
        }),
    ...(plan.welcome === null ? {} : { welcome: plan.welcome }),
    ...(plan.onboarding === null
      ? {}
      : {
          onboarding: {
            welcome: plan.onboarding.welcome,
            rules: plan.onboarding.rules,
            questions: plan.onboarding.questions.map((question) => ({
              title: question.title,
              multiple: question.multiple,
              required: question.required,
              options: question.options.map((option) => ({ label: option.label, roles: option.roles })),
            })),
          },
        }),
    ...(plan.suggestedBots.length === 0
      ? {}
      : {
          suggested_bots: plan.suggestedBots.map((bot) => ({
            name: bot.name,
            source: bot.source,
            why: bot.why,
          })),
        }),
    ...(plan.stickerPacks.length === 0 ? {} : { sticker_packs: plan.stickerPacks }),
  };
}

/** The plan as pretty UTF-8 JSON, with a final line feed. */
export function serializeSpaceTemplate(plan: SpaceTemplatePlan): string {
  return `${JSON.stringify(spaceTemplateDocument(plan), null, 2)}\n`;
}

function base64UrlEncode(text: string): string {
  const bytes = new TextEncoder().encode(text);
  let binary = "";
  for (let offset = 0; offset < bytes.length; offset += 0x8000) {
    binary += String.fromCharCode(...bytes.subarray(offset, offset + 0x8000));
  }
  return btoa(binary).replace(/\+/gu, "-").replace(/\//gu, "_").replace(/=+$/u, "");
}

function base64UrlDecode(value: string): string | null {
  try {
    const padded = value.replace(/-/gu, "+").replace(/_/gu, "/")
      + "=".repeat((4 - (value.length % 4)) % 4);
    const binary = atob(padded);
    const bytes = new Uint8Array(binary.length);
    for (let index = 0; index < binary.length; index += 1) bytes[index] = binary.charCodeAt(index);
    return new TextDecoder("utf-8", { fatal: true }).decode(bytes);
  } catch {
    return null;
  }
}

export const SPACE_TEMPLATE_LINK_PREFIX = "yappers-template:";

/** The link for `plan`, or `null` when its JSON is too large for a link. */
export function encodeSpaceTemplateLink(plan: SpaceTemplatePlan): string | null {
  const text = serializeSpaceTemplate(plan);
  if (new TextEncoder().encode(text).byteLength > SPACE_TEMPLATE_LINK_MAX_JSON_BYTES) return null;
  const encoded = base64UrlEncode(text);
  return `${SPACE_TEMPLATE_LINK_PREFIX}${encoded}`;
}

/** The longest base64url payload a link to the largest linkable JSON has. */
const SPACE_TEMPLATE_LINK_MAX_PAYLOAD = Math.ceil((SPACE_TEMPLATE_LINK_MAX_JSON_BYTES * 4) / 3);

/** The JSON a `yappers-template:` link carries, or `null` for anything else. */
export function decodeSpaceTemplateLink(value: string): string | null {
  const trimmed = value.trim();
  if (!trimmed.startsWith(SPACE_TEMPLATE_LINK_PREFIX)) return null;
  const payload = trimmed.slice(SPACE_TEMPLATE_LINK_PREFIX.length);
  // An over-long link is refused before anything is decoded.
  if (payload.length === 0 || payload.length > SPACE_TEMPLATE_LINK_MAX_PAYLOAD) return null;
  return base64UrlDecode(payload);
}

export function isSpaceTemplateLink(value: string): boolean {
  return value.trim().startsWith(SPACE_TEMPLATE_LINK_PREFIX);
}

/**
 * The host an import link would contact, without fetching: GitHub paths go
 * through raw.githubusercontent.com; an embedded link contacts nobody.
 */
export function spaceTemplateLinkHost(value: string): string {
  const link = value.trim();
  if (link.startsWith("github:")) return "raw.githubusercontent.com";
  if (isSpaceTemplateLink(link)) return "";
  try {
    const url = new URL(link);
    if (url.protocol !== "https:") return "";
    const host = url.hostname.toLowerCase();
    if (host === "github.com" || host === "www.github.com") return "raw.githubusercontent.com";
    return url.pathname.endsWith(".json") ? host : "";
  } catch {
    return "";
  }
}

/** The link a saved file should be shared as, or why it cannot be. */
export function spaceTemplateShareLink(plan: SpaceTemplatePlan): { ok: true; link: string } | { ok: false; reason: "too_large" } {
  const link = encodeSpaceTemplateLink(plan);
  return link === null ? { ok: false, reason: "too_large" } : { ok: true, link };
}
