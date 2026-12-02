// Reads and validates a Yappers Space template (`docs/space-templates.md`).
// Pure: it returns a plan or one stable error code, and never creates
// anything. Unknown fields are ignored; every known field is trimmed and
// bounded the way the normal create/edit paths bound it. A list over its bound
// is `bound`, a broken reference is `reference`, a repeated name is
// `duplicate`, and a value of the wrong shape is `invalid`.

import {
  SCOPED_AUTOMOD_MAX_DOMAINS,
  SCOPED_AUTOMOD_MAX_EXEMPT_ROLES,
  SCOPED_AUTOMOD_MAX_MENTIONS,
  SCOPED_AUTOMOD_MAX_RATE,
  SCOPED_AUTOMOD_MAX_REPEAT,
  SCOPED_AUTOMOD_MAX_REPEAT_WINDOW_SECONDS,
} from "../../bridge/scopedAutoModBridge";
import type { ScopedAutoModAction, ScopedAutoModLinkMode } from "../../bridge/scopedAutoModBridge";
import { SCOPED_JOIN_GUARD_MAX_MINUTES } from "../../bridge/scopedModerationBridge";
import {
  SCOPED_ONBOARDING_LABEL_MAX_BYTES,
  SCOPED_ONBOARDING_MAX_OPTIONS,
  SCOPED_ONBOARDING_MAX_QUESTIONS,
  SCOPED_ONBOARDING_MAX_ROLES,
  SCOPED_ONBOARDING_MAX_RULES,
  SCOPED_ONBOARDING_RULE_MAX_BYTES,
  SCOPED_ONBOARDING_TITLE_MAX_BYTES,
  SCOPED_ONBOARDING_WELCOME_MAX_BYTES,
} from "../../bridge/scopedOnboardingBridge";
import { SCOPED_PERMISSIONS, type ScopedPermission } from "../../bridge/scopedRolesBridge";
import {
  CHANNEL_TOPIC_MAX_BYTES,
  normalizeChannelTopic,
} from "../scopedSpaces/scopedChannelEditModel";
import { normalizeDomainInput } from "../scopedSpaces/autoModModel";
import { roleOfferable } from "../scopedSpaces/onboarding/onboardingModel";

import {
  SPACE_TEMPLATE_FORMAT,
  SPACE_TEMPLATE_ICON_MAX_BYTES,
  SPACE_TEMPLATE_MAX_BOTS,
  SPACE_TEMPLATE_MAX_BYTES,
  SPACE_TEMPLATE_MAX_CATEGORIES,
  SPACE_TEMPLATE_MAX_CHANNELS,
  SPACE_TEMPLATE_MAX_FORUM_TAGS,
  SPACE_TEMPLATE_MAX_ROLES,
  SPACE_TEMPLATE_MAX_STICKER_PACKS,
  SPACE_TEMPLATE_VERSION,
  type SpaceTemplateAutoMod,
  type SpaceTemplateBot,
  type SpaceTemplateChannel,
  type SpaceTemplateChannelKind,
  type SpaceTemplateErrorCode,
  type SpaceTemplateIcon,
  type SpaceTemplateJoinGuard,
  type SpaceTemplateOnboarding,
  type SpaceTemplateOnboardingQuestion,
  type SpaceTemplateParseResult,
  type SpaceTemplatePlan,
  type SpaceTemplateRole,
} from "./format";

const SPACE_NAME_MAX_BYTES = 128;
const CHANNEL_NAME_MAX_BYTES = 100;
const CATEGORY_NAME_MAX_BYTES = 100;
const ROLE_NAME_MAX_BYTES = 100;
const DESCRIPTION_MAX_BYTES = 1024;
const WELCOME_MAX_BYTES = CHANNEL_TOPIC_MAX_BYTES;
const BOT_NAME_MAX_BYTES = 64;
const BOT_SOURCE_MAX_BYTES = 512;
const BOT_WHY_MAX_BYTES = 200;
const STICKER_LINK_MAX_BYTES = 2048;
const SLOW_MODE_MAX_SECONDS = 21_600;
const ACCENT_PATTERN = /^#[0-9a-fA-F]{6}$/u;
const LOCALE_PATTERN = /^[A-Za-z]{2,8}(-[A-Za-z0-9]{1,8})*$/u;
const ICON_PATTERN = /^data:image\/(png|webp);base64,([A-Za-z0-9+/]+={0,2})$/u;
const PNG_MAGIC = [0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a] as const;
/** The Space avatar's bounds: each side and the pixel count. */
const ICON_MAX_SIDE = 1024;
const ICON_MAX_PIXELS = 1_048_576;
/** C0 and C1 control characters, which the authoring calls refuse in a name. */
const CONTROL = /\p{Cc}/u;
/** The reserved access name; never a role definition. */
const EVERYONE = "@everyone";

type Parsed<T> = { ok: true; value: T } | { ok: false; code: SpaceTemplateErrorCode };

function ok<T>(value: T): Parsed<T> {
  return { ok: true, value };
}

function bad<T>(code: SpaceTemplateErrorCode): Parsed<T> {
  return { ok: false, code };
}

function bytesLength(value: string): number {
  return new TextEncoder().encode(value).byteLength;
}

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

function trimmed(value: string): string {
  return value.trim();
}

function readString(
  value: unknown,
  maxBytes: number,
  allowEmpty: boolean,
): string | null {
  if (typeof value !== "string") return null;
  const text = trimmed(value);
  if (!allowEmpty && text.length === 0) return null;
  if (bytesLength(text) > maxBytes || CONTROL.test(text)) return null;
  return text;
}

function stringArray(value: unknown, max: number): Parsed<string[]> {
  if (value === undefined) return ok([]);
  if (!Array.isArray(value)) return bad("invalid");
  if (value.length > max) return bad("bound");
  const result: string[] = [];
  for (const item of value) {
    if (typeof item !== "string") return bad("invalid");
    const text = trimmed(item);
    if (text.length === 0 || bytesLength(text) > 255 || CONTROL.test(text)) return bad("name");
    if (result.includes(text)) return bad("duplicate");
    result.push(text);
  }
  return ok(result);
}

function decodeBase64(value: string): Uint8Array | null {
  try {
    const binary = atob(value);
    const bytes = new Uint8Array(binary.length);
    for (let index = 0; index < binary.length; index += 1) bytes[index] = binary.charCodeAt(index);
    return bytes;
  } catch {
    return null;
  }
}

/** The image's width and height from its PNG IHDR or WebP VP8/VP8L/VP8X header. */
function iconSize(bytes: Uint8Array, mediaType: "image/png" | "image/webp"): [number, number] | null {
  const ascii = (from: number, to: number) => String.fromCharCode(...bytes.subarray(from, to));
  const view = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength);
  if (mediaType === "image/png") {
    if (bytes.length < 24 || view.getUint32(8) !== 13 || ascii(12, 16) !== "IHDR") return null;
    return [view.getUint32(16), view.getUint32(20)];
  }
  if (bytes.length < 30) return null;
  const chunk = ascii(12, 16);
  if (chunk === "VP8 ") {
    if (bytes[23] !== 0x9d || bytes[24] !== 0x01 || bytes[25] !== 0x2a) return null;
    return [view.getUint16(26, true) & 0x3fff, view.getUint16(28, true) & 0x3fff];
  }
  if (chunk === "VP8L") {
    if (bytes[20] !== 0x2f) return null;
    const bits = view.getUint32(21, true);
    return [(bits & 0x3fff) + 1, ((bits >>> 14) & 0x3fff) + 1];
  }
  if (chunk === "VP8X") {
    const width = (bytes[24]! | (bytes[25]! << 8) | (bytes[26]! << 16)) + 1;
    const height = (bytes[27]! | (bytes[28]! << 8) | (bytes[29]! << 16)) + 1;
    return [width, height];
  }
  return null;
}

function parseIcon(value: unknown): Parsed<SpaceTemplateIcon | null> {
  if (value === undefined || value === null) return ok(null);
  if (typeof value !== "string") return bad("icon");
  const match = ICON_PATTERN.exec(value);
  if (match === null) return bad("icon");
  const mediaType = match[1] === "png" ? "image/png" : "image/webp";
  const base64 = match[2];
  const bytes = decodeBase64(base64);
  if (bytes === null || bytes.length === 0 || bytes.length > SPACE_TEMPLATE_ICON_MAX_BYTES) {
    return bad("icon");
  }
  if (mediaType === "image/png") {
    if (bytes.length < PNG_MAGIC.length || PNG_MAGIC.some((byte, index) => bytes[index] !== byte)) {
      return bad("icon");
    }
  } else if (bytes.length < 12 || String.fromCharCode(...bytes.subarray(0, 4)) !== "RIFF"
    || String.fromCharCode(...bytes.subarray(8, 12)) !== "WEBP") {
    return bad("icon");
  }
  const size = iconSize(bytes, mediaType);
  if (size === null) return bad("icon");
  const [width, height] = size;
  if (width < 1 || height < 1 || width > ICON_MAX_SIDE || height > ICON_MAX_SIDE
    || width * height > ICON_MAX_PIXELS) {
    return bad("icon");
  }
  return ok({ mediaType, base64 });
}

function parseCategories(value: unknown): Parsed<string[]> {
  if (value === undefined) return ok([]);
  if (!Array.isArray(value)) return bad("invalid");
  if (value.length > SPACE_TEMPLATE_MAX_CATEGORIES) return bad("bound");
  const categories: string[] = [];
  for (const item of value) {
    const name = readString(item, CATEGORY_NAME_MAX_BYTES, false);
    if (name === null) return bad("name");
    if (categories.includes(name)) return bad("duplicate");
    categories.push(name);
  }
  return ok(categories);
}

function parseRoles(value: unknown): Parsed<SpaceTemplateRole[]> {
  if (value === undefined) return ok([]);
  if (!Array.isArray(value)) return bad("invalid");
  if (value.length > SPACE_TEMPLATE_MAX_ROLES) return bad("bound");
  const roles: SpaceTemplateRole[] = [];
  for (const item of value) {
    if (!isRecord(item)) return bad("invalid");
    const name = readString(item.name, ROLE_NAME_MAX_BYTES, false);
    if (name === null || name.toLowerCase() === EVERYONE) return bad("name");
    if (roles.some((role) => role.name === name)) return bad("duplicate");
    let color: number | null = null;
    if (item.color !== undefined && item.color !== null) {
      if (typeof item.color !== "string" || !ACCENT_PATTERN.test(item.color)) return bad("invalid");
      color = Number.parseInt(item.color.slice(1), 16);
    }
    const permissions: ScopedPermission[] = [];
    if (item.permissions !== undefined) {
      if (!Array.isArray(item.permissions)) return bad("invalid");
      for (const permission of item.permissions) {
        if (typeof permission !== "string"
          || !(SCOPED_PERMISSIONS as readonly string[]).includes(permission)) {
          return bad("permission");
        }
        if (permissions.includes(permission as ScopedPermission)) return bad("duplicate");
        permissions.push(permission as ScopedPermission);
      }
      permissions.sort();
    }
    const hoist = item.hoist === undefined ? false : item.hoist;
    if (typeof hoist !== "boolean") return bad("invalid");
    roles.push({ name, color, permissions, hoist });
  }
  return ok(roles);
}

function parseChannel(
  value: unknown,
  categories: readonly string[],
  roleNames: readonly string[],
): Parsed<SpaceTemplateChannel> {
  if (!isRecord(value)) return bad("invalid");
  const name = readString(value.name, CHANNEL_NAME_MAX_BYTES, false);
  if (name === null) return bad("name");
  const kind = value.kind;
  if (kind !== "text" && kind !== "voice" && kind !== "forum") return bad("kind");
  let category: string | null = null;
  if (value.category !== undefined && value.category !== null) {
    if (typeof value.category !== "string") return bad("invalid");
    category = trimmed(value.category);
    if (category.length === 0 || !categories.includes(category)) return bad("reference");
  }
  let topic: string | null = null;
  if (value.topic !== undefined && value.topic !== null) {
    if (typeof value.topic !== "string") return bad("invalid");
    const normalized = normalizeChannelTopic(value.topic);
    if (normalized.length > 0) {
      if (bytesLength(normalized) > CHANNEL_TOPIC_MAX_BYTES) return bad("bound");
      topic = normalized;
    }
  }
  const slowMode = value.slow_mode ?? 0;
  if (typeof slowMode !== "number" || !Number.isInteger(slowMode)
    || slowMode < 0 || slowMode > SLOW_MODE_MAX_SECONDS) return bad("invalid");
  let forumTags: string[] = [];
  if (value.forum_tags !== undefined) {
    if (!Array.isArray(value.forum_tags)) return bad("invalid");
    if (value.forum_tags.length > SPACE_TEMPLATE_MAX_FORUM_TAGS) return bad("bound");
    if (kind !== "forum") return bad("invalid");
    for (const tag of value.forum_tags) {
      if (typeof tag !== "string") return bad("invalid");
      const text = trimmed(tag);
      if (text.length === 0 || [...text].length > 20 || CONTROL.test(text)) return bad("invalid");
      if (forumTags.includes(text)) return bad("duplicate");
      forumTags.push(text);
    }
  }
  const readOnly = stringArray(value.read_only_for, SPACE_TEMPLATE_MAX_ROLES);
  if (!readOnly.ok) return bad(readOnly.code);
  const privateTo = stringArray(value.private_to, SPACE_TEMPLATE_MAX_ROLES);
  if (!privateTo.ok) return bad(privateTo.code);
  if (privateTo.value.includes(EVERYONE)) return bad("invalid");
  if (readOnly.value.includes(EVERYONE) && privateTo.value.length > 0) return bad("invalid");
  if (readOnly.value.some((role) => privateTo.value.includes(role))) return bad("invalid");
  const writers = stringArray(value.writers, SPACE_TEMPLATE_MAX_ROLES);
  if (!writers.ok) return bad(writers.code);
  // A writer is a role that posts where everyone else only reads.
  if (writers.value.length > 0 && !readOnly.value.includes(EVERYONE)) return bad("invalid");
  if (writers.value.some((role) => readOnly.value.includes(role) || privateTo.value.includes(role))) {
    return bad("invalid");
  }
  for (const role of writers.value) {
    if (!roleNames.includes(role)) return bad("reference");
  }
  for (const role of readOnly.value) {
    if (role !== EVERYONE && !roleNames.includes(role)) return bad("reference");
  }
  for (const role of privateTo.value) {
    if (!roleNames.includes(role)) return bad("reference");
  }
  return ok({
    name,
    kind: kind as SpaceTemplateChannelKind,
    category,
    topic,
    slowMode,
    forumTags,
    readOnlyFor: readOnly.value,
    writers: writers.value,
    privateTo: privateTo.value,
  });
}

function parseChannels(
  value: unknown,
  categories: readonly string[],
  roleNames: readonly string[],
): Parsed<SpaceTemplateChannel[]> {
  if (!Array.isArray(value)) return bad("invalid");
  if (value.length > SPACE_TEMPLATE_MAX_CHANNELS) return bad("bound");
  const channels: SpaceTemplateChannel[] = [];
  for (const item of value) {
    const channel = parseChannel(item, categories, roleNames);
    if (!channel.ok) return channel;
    if (channels.some((existing) => existing.name === channel.value.name)) return bad("duplicate");
    channels.push(channel.value);
  }
  return ok(channels);
}

const LINK_MODES: Readonly<Record<string, ScopedAutoModLinkMode>> = {
  off: "off",
  block_all: "blockAll",
  allow: "allow",
  block: "block",
};

function action(value: unknown, fallback: ScopedAutoModAction): ScopedAutoModAction | null {
  if (value === undefined) return fallback;
  return value === "hold" || value === "block" ? value : null;
}

function roleName(value: unknown, roles: readonly string[], allowNull: boolean): string | null | false {
  if (value === undefined || value === null) return allowNull ? null : false;
  if (typeof value !== "string") return false;
  const name = trimmed(value);
  return roles.includes(name) ? name : false;
}

function parseAutoMod(value: unknown, roleNames: readonly string[]): SpaceTemplateAutoMod | null | false {
  if (value === undefined || value === null) return null;
  if (!isRecord(value)) return false;
  const linkMode = value.link_mode === undefined ? "off"
    : typeof value.link_mode === "string" && Object.hasOwn(LINK_MODES, value.link_mode)
      ? LINK_MODES[value.link_mode] : undefined;
  if (linkMode === undefined) return false;
  const linkAction = action(value.link_action, "hold");
  const mentionAction = action(value.mention_action, "hold");
  if (linkAction === null || mentionAction === null) return false;
  const linkExemptRole = roleName(value.link_exempt_role, roleNames, true);
  if (linkExemptRole === false) return false;
  if (value.link_domains !== undefined && !Array.isArray(value.link_domains)) return false;
  const domains: string[] = [];
  for (const domain of (value.link_domains ?? []) as unknown[]) {
    if (typeof domain !== "string") return false;
    const text = normalizeDomainInput(domain);
    if (text === null || domains.includes(text)) return false;
    domains.push(text);
  }
  domains.sort();
  if (domains.length > SCOPED_AUTOMOD_MAX_DOMAINS) return false;
  const exempt: string[] = [];
  if (value.exempt_roles !== undefined) {
    if (!Array.isArray(value.exempt_roles)) return false;
    for (const entry of value.exempt_roles) {
      const name = roleName(entry, roleNames, false);
      if (name === false || name === null || exempt.includes(name)) return false;
      exempt.push(name);
    }
  }
  if (exempt.length > SCOPED_AUTOMOD_MAX_EXEMPT_ROLES) return false;
  const number = (input: unknown, min: number, max: number, fallback: number): number | null => {
    if (input === undefined) return fallback;
    return typeof input === "number" && Number.isInteger(input) && input >= min && input <= max ? input : null;
  };
  const mentionLimit = number(value.mention_limit, 0, SCOPED_AUTOMOD_MAX_MENTIONS, 0);
  const repeatCount = number(value.repeat_count, 0, SCOPED_AUTOMOD_MAX_REPEAT, 0);
  const repeatWindow = number(value.repeat_window_seconds, 0, SCOPED_AUTOMOD_MAX_REPEAT_WINDOW_SECONDS, 0);
  const rateCount = number(value.rate_count, 0, SCOPED_AUTOMOD_MAX_RATE, 0);
  if (mentionLimit === null || repeatCount === null || repeatWindow === null || rateCount === null) return false;
  if (repeatCount > 0 && repeatWindow === 0) return false;
  return {
    linkMode,
    linkAction,
    linkExemptRole: linkExemptRole as string | null,
    linkDomains: domains,
    mentionLimit,
    mentionAction,
    repeatCount,
    repeatWindowSeconds: repeatWindow,
    rateCount,
    exemptRoles: exempt.sort(),
  };
}

function parseJoinGuard(value: unknown): SpaceTemplateJoinGuard | null | false {
  if (value === undefined || value === null) return null;
  if (!isRecord(value)) return false;
  const lockdown = value.lockdown ?? false;
  if (typeof lockdown !== "boolean") return false;
  const maxJoins = value.max_joins ?? 0;
  const perMinutes = value.per_minutes ?? 0;
  if (typeof maxJoins !== "number" || !Number.isInteger(maxJoins)
    || maxJoins < 0 || maxJoins > 65_535) return false;
  if (typeof perMinutes !== "number" || !Number.isInteger(perMinutes)
    || perMinutes < 0 || perMinutes > SCOPED_JOIN_GUARD_MAX_MINUTES) return false;
  if ((maxJoins === 0) !== (perMinutes === 0)) return false;
  return { lockdown, maxJoins, perMinutes };
}

function parseOnboardingQuestion(
  value: unknown,
  roles: readonly SpaceTemplateRole[],
  used: Set<string>,
): Parsed<SpaceTemplateOnboardingQuestion> {
  if (!isRecord(value)) return bad("invalid");
  // `readString` refuses control characters, so a title or an answer is one line.
  const title = readString(value.title, SCOPED_ONBOARDING_TITLE_MAX_BYTES, false);
  if (title === null) return bad("name");
  const multiple = value.multiple ?? false;
  const required = value.required ?? false;
  if (typeof multiple !== "boolean" || typeof required !== "boolean") return bad("invalid");
  if (!Array.isArray(value.options)) return bad("invalid");
  if (value.options.length > SCOPED_ONBOARDING_MAX_OPTIONS) return bad("bound");
  if (value.options.length === 0) return bad("invalid");
  const options: SpaceTemplateOnboardingQuestion["options"] = [];
  for (const item of value.options) {
    if (!isRecord(item)) return bad("invalid");
    const label = readString(item.label, SCOPED_ONBOARDING_LABEL_MAX_BYTES, false);
    if (label === null) return bad("name");
    const names = stringArray(item.roles, SCOPED_ONBOARDING_MAX_ROLES);
    if (!names.ok) return bad(names.code);
    for (const name of names.value) {
      const role = roles.find((candidate) => candidate.name === name);
      if (role === undefined) return bad("reference");
      // Every role an answer gives becomes self-assignable, so it may hold member permissions only.
      if (!roleOfferable(role.permissions)) return bad("permission");
      used.add(name);
    }
    options.push({ label, roles: names.value });
  }
  return ok({ title, multiple, required, options });
}

function parseOnboarding(
  value: unknown,
  roles: readonly SpaceTemplateRole[],
): Parsed<SpaceTemplateOnboarding | null> {
  if (value === undefined || value === null) return ok(null);
  if (!isRecord(value)) return bad("invalid");
  let welcome = "";
  if (value.welcome !== undefined && value.welcome !== null) {
    if (typeof value.welcome !== "string") return bad("invalid");
    welcome = trimmed(value.welcome);
    if (bytesLength(welcome) > SCOPED_ONBOARDING_WELCOME_MAX_BYTES) return bad("bound");
  }
  const rules: string[] = [];
  if (value.rules !== undefined) {
    if (!Array.isArray(value.rules)) return bad("invalid");
    for (const rule of value.rules) {
      if (typeof rule !== "string") return bad("invalid");
      const text = trimmed(rule);
      if (text.length === 0) continue;
      if (bytesLength(text) > SCOPED_ONBOARDING_RULE_MAX_BYTES) return bad("bound");
      rules.push(text);
    }
    if (rules.length > SCOPED_ONBOARDING_MAX_RULES) return bad("bound");
  }
  const questions: SpaceTemplateOnboardingQuestion[] = [];
  const used = new Set<string>();
  if (value.questions !== undefined) {
    if (!Array.isArray(value.questions)) return bad("invalid");
    if (value.questions.length > SCOPED_ONBOARDING_MAX_QUESTIONS) return bad("bound");
    for (const item of value.questions) {
      const question = parseOnboardingQuestion(item, roles, used);
      if (!question.ok) return question;
      questions.push(question.value);
    }
  }
  if (used.size > SCOPED_ONBOARDING_MAX_ROLES) return bad("bound");
  if (welcome.length === 0 && rules.length === 0 && questions.length === 0) return ok(null);
  return ok({ welcome, rules, questions });
}

function isBotSource(source: string): boolean {
  if (source.startsWith("github:")) {
    const segments = source.slice("github:".length).split("/").filter((segment) => segment.length > 0);
    return segments.length >= 2 && segments.every((segment) => /^[A-Za-z0-9._-]{1,255}$/u.test(segment));
  }
  try {
    const url = new URL(source);
    return url.protocol === "https:" && url.hostname.length > 0
      && url.username === "" && url.password === "" && url.hash === "";
  } catch {
    return false;
  }
}

function isStickerPackLink(link: string): boolean {
  try {
    const url = new URL(link);
    return url.protocol === "https:" && url.hostname.length > 0;
  } catch {
    return false;
  }
}

function parseBots(value: unknown): Parsed<SpaceTemplateBot[]> {
  if (value === undefined) return ok([]);
  if (!Array.isArray(value)) return bad("invalid");
  if (value.length > SPACE_TEMPLATE_MAX_BOTS) return bad("bound");
  const bots: SpaceTemplateBot[] = [];
  for (const item of value) {
    if (!isRecord(item)) return bad("invalid");
    const name = readString(item.name, BOT_NAME_MAX_BYTES, false);
    const source = readString(item.source, BOT_SOURCE_MAX_BYTES, false);
    const why = readString(item.why, BOT_WHY_MAX_BYTES, false);
    if (name === null || why === null) return bad("name");
    if (source === null || !isBotSource(source)) return bad("link");
    bots.push({ name, source, why });
  }
  return ok(bots);
}

function parseStickerPacks(value: unknown): Parsed<string[]> {
  if (value === undefined) return ok([]);
  if (!Array.isArray(value)) return bad("invalid");
  if (value.length > SPACE_TEMPLATE_MAX_STICKER_PACKS) return bad("bound");
  const links: string[] = [];
  for (const item of value) {
    if (typeof item !== "string") return bad("invalid");
    const text = trimmed(item);
    if (bytesLength(text) > STICKER_LINK_MAX_BYTES || !isStickerPackLink(text)) return bad("link");
    if (links.includes(text)) return bad("duplicate");
    links.push(text);
  }
  return ok(links);
}

/** Reads `text` into a plan, or one stable code. */
export function parseSpaceTemplate(text: string): SpaceTemplateParseResult {
  if (bytesLength(text) > SPACE_TEMPLATE_MAX_BYTES) return { ok: false, code: "too_large" };
  let parsed: unknown;
  try {
    parsed = JSON.parse(text);
  } catch {
    return { ok: false, code: "not_json" };
  }
  if (!isRecord(parsed)) return { ok: false, code: "invalid" };
  if (parsed.format !== SPACE_TEMPLATE_FORMAT) return { ok: false, code: "format" };
  if (parsed.version !== SPACE_TEMPLATE_VERSION) return { ok: false, code: "version" };

  const name = readString(parsed.name, SPACE_NAME_MAX_BYTES, false);
  const description = readString(parsed.description, DESCRIPTION_MAX_BYTES, true);
  if (name === null || description === null) return { ok: false, code: "name" };
  let locale = "en";
  if (parsed.locale !== undefined) {
    if (typeof parsed.locale !== "string" || !LOCALE_PATTERN.test(parsed.locale) || parsed.locale.length > 35) {
      return { ok: false, code: "invalid" };
    }
    locale = parsed.locale;
  }
  const icon = parseIcon(parsed.icon);
  if (!icon.ok) return icon;
  let accent: string | null = null;
  if (parsed.accent !== undefined && parsed.accent !== null) {
    if (typeof parsed.accent !== "string" || !ACCENT_PATTERN.test(parsed.accent)) {
      return { ok: false, code: "invalid" };
    }
    accent = parsed.accent.toLowerCase();
  }
  const categories = parseCategories(parsed.categories);
  if (!categories.ok) return categories;
  const roles = parseRoles(parsed.roles);
  if (!roles.ok) return roles;
  const roleNames = roles.value.map((role) => role.name);
  const channels = parseChannels(parsed.channels, categories.value, roleNames);
  if (!channels.ok) return channels;
  const automod = parseAutoMod(parsed.automod, roleNames);
  if (automod === false) return { ok: false, code: "automod" };
  const joinGuard = parseJoinGuard(parsed.join_guard);
  if (joinGuard === false) return { ok: false, code: "join_guard" };
  let welcome: string | null = null;
  if (parsed.welcome !== undefined && parsed.welcome !== null) {
    if (typeof parsed.welcome !== "string") return { ok: false, code: "invalid" };
    const normalized = normalizeChannelTopic(parsed.welcome);
    if (normalized.length > 0) {
      if (bytesLength(normalized) > WELCOME_MAX_BYTES) return { ok: false, code: "bound" };
      welcome = normalized;
    }
  }
  const onboarding = parseOnboarding(parsed.onboarding, roles.value);
  if (!onboarding.ok) return onboarding;
  const suggestedBots = parseBots(parsed.suggested_bots);
  if (!suggestedBots.ok) return suggestedBots;
  const stickerPacks = parseStickerPacks(parsed.sticker_packs);
  if (!stickerPacks.ok) return stickerPacks;

  return {
    ok: true,
    plan: {
      name,
      description,
      locale,
      icon: icon.value,
      accent,
      categories: categories.value,
      channels: channels.value,
      roles: roles.value,
      automod,
      joinGuard,
      welcome,
      onboarding: onboarding.value,
      suggestedBots: suggestedBots.value,
      stickerPacks: stickerPacks.value,
    },
  };
}
