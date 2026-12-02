// The published Yappers Space template format, version 1
// (`docs/space-templates.md`): the named permission strings are the bridge's
// own `ScopedPermission` union, so the file never carries bit numbers.

import type { ScopedAutoModAction, ScopedAutoModLinkMode } from "../../bridge/scopedAutoModBridge";
import type { ScopedPermission } from "../../bridge/scopedRolesBridge";

export const SPACE_TEMPLATE_FORMAT = "yappers-space-template";
export const SPACE_TEMPLATE_VERSION = 1;

/** The largest template file, in UTF-8 bytes. */
export const SPACE_TEMPLATE_MAX_BYTES = 1024 * 1024;
/** The most channels one template may list. */
export const SPACE_TEMPLATE_MAX_CHANNELS = 200;
/** The most categories one template may list. */
export const SPACE_TEMPLATE_MAX_CATEGORIES = 50;
/** The most roles one template may list. */
export const SPACE_TEMPLATE_MAX_ROLES = 100;
/** The most tags one forum channel may list (the app's existing forum bound). */
export const SPACE_TEMPLATE_MAX_FORUM_TAGS = 20;
/** A forum tag name's character bound (the app's existing bound). */
export const SPACE_TEMPLATE_FORUM_TAG_NAME_MAX = 20;
/** The most suggested bots one template may list. */
export const SPACE_TEMPLATE_MAX_BOTS = 20;
/** The most sticker pack links one template may list. */
export const SPACE_TEMPLATE_MAX_STICKER_PACKS = 20;
/** The largest decoded icon, in bytes. */
export const SPACE_TEMPLATE_ICON_MAX_BYTES = 256 * 1024;
/** The largest template JSON that may travel as a link. */
export const SPACE_TEMPLATE_LINK_MAX_JSON_BYTES = 16 * 1024;
/** The file name Save as template suggests. */
export const SPACE_TEMPLATE_FILE_NAME = "space-template.json";

export type SpaceTemplateChannelKind = "text" | "voice" | "forum";
export type SpaceTemplateIconMediaType = "image/png" | "image/webp";

export interface SpaceTemplateIcon {
  mediaType: SpaceTemplateIconMediaType;
  /** The payload after the data URL's comma, unchanged. */
  base64: string;
}

export interface SpaceTemplateRole {
  name: string;
  /** `0xRRGGBB`, or `null` for the default. */
  color: number | null;
  permissions: ScopedPermission[];
  hoist: boolean;
}

export interface SpaceTemplateChannel {
  name: string;
  kind: SpaceTemplateChannelKind;
  category: string | null;
  topic: string | null;
  slowMode: number;
  forumTags: string[];
  readOnlyFor: string[];
  /** Roles that may post in a channel read-only for everyone else (`readOnlyFor` holds `@everyone`). */
  writers: string[];
  privateTo: string[];
}

/** The rule with role names where the bridge carries role ids. */
export interface SpaceTemplateAutoMod {
  linkMode: ScopedAutoModLinkMode;
  linkAction: ScopedAutoModAction;
  linkExemptRole: string | null;
  linkDomains: string[];
  mentionLimit: number;
  mentionAction: ScopedAutoModAction;
  repeatCount: number;
  repeatWindowSeconds: number;
  rateCount: number;
  exemptRoles: string[];
}

export interface SpaceTemplateJoinGuard {
  lockdown: boolean;
  maxJoins: number;
  perMinutes: number;
}

export interface SpaceTemplateBot {
  name: string;
  source: string;
  why: string;
}

/** One answer of an onboarding question, giving the roles named here (names from `roles`). */
export interface SpaceTemplateOnboardingOption {
  label: string;
  roles: string[];
}

export interface SpaceTemplateOnboardingQuestion {
  title: string;
  multiple: boolean;
  required: boolean;
  options: SpaceTemplateOnboardingOption[];
}

/** The Space's onboarding (`docs/space-templates.md`), with role names where the bridge carries role ids. */
export interface SpaceTemplateOnboarding {
  welcome: string;
  rules: string[];
  questions: SpaceTemplateOnboardingQuestion[];
}

/** The normalized, validated plan every reader and the applier share. */
export interface SpaceTemplatePlan {
  name: string;
  description: string;
  locale: string;
  icon: SpaceTemplateIcon | null;
  accent: string | null;
  categories: string[];
  channels: SpaceTemplateChannel[];
  roles: SpaceTemplateRole[];
  automod: SpaceTemplateAutoMod | null;
  joinGuard: SpaceTemplateJoinGuard | null;
  welcome: string | null;
  onboarding: SpaceTemplateOnboarding | null;
  suggestedBots: SpaceTemplateBot[];
  stickerPacks: string[];
}

export const SPACE_TEMPLATE_ERROR_CODES = [
  "not_json",
  "format",
  "version",
  "too_large",
  "invalid",
  "bound",
  "name",
  "duplicate",
  "kind",
  "reference",
  "permission",
  "icon",
  "automod",
  "join_guard",
  "link",
] as const;

export type SpaceTemplateErrorCode = (typeof SPACE_TEMPLATE_ERROR_CODES)[number];

export type SpaceTemplateParseResult =
  | { ok: true; plan: SpaceTemplatePlan }
  | { ok: false; code: SpaceTemplateErrorCode };
