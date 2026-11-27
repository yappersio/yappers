// Create a Space from a Discord server template (`discord_template.rs`).
// `discordTemplatePreview` reads the pasted link in the host, fetches the
// template from discord.com and answers the Space it would make; in Private
// mode, without `acknowledgeIp`, it is refused
// `discord_template_privacy_required` before any request leaves the device.
// `discordTemplateCreate` builds the last preview as a new Space.

import { invoke } from "@tauri-apps/api/core";

import { BridgeValidationError } from "./commandErrors";
import { array, assertScopedId, record } from "./scopedValidation";

export type DiscordChannelKind = "text" | "voice";
export type DiscordChannelAccess = "open" | "read_only" | "private";

export interface DiscordTemplateChannel {
  name: string;
  kind: DiscordChannelKind;
  access: DiscordChannelAccess;
  topic: string | null;
}

export interface DiscordTemplateCategory {
  name: string;
  channels: DiscordTemplateChannel[];
}

export interface DiscordTemplateRole {
  name: string;
  /** `0xRRGGBB`, `null` for the default colour. */
  color: number | null;
  hoist: boolean;
}

export const DISCORD_SKIP_KINDS = [
  "administrator_on_everyone",
  "unmapped_permissions",
  "member_overwrites",
  "channel_permissions",
  "role_restriction",
  "slowmode",
  "voice_user_limit",
  "age_restricted",
  "forum_as_text",
  "stage_as_voice",
  "unsupported_channel",
  "afk_channel",
  "verification_level",
  "explicit_content_filter",
  "role_icon",
  "server_language",
] as const;
export type DiscordSkipKind = (typeof DISCORD_SKIP_KINDS)[number];

export interface DiscordTemplateSkip {
  kind: DiscordSkipKind;
  /** The role, channel or category it is about, as named in the template. */
  subject: string | null;
  /** Discord permission names, a count or a value. */
  details: string[];
}

export interface DiscordTemplatePreview {
  code: string;
  name: string;
  description: string | null;
  roles: DiscordTemplateRole[];
  uncategorized: DiscordTemplateChannel[];
  categories: DiscordTemplateCategory[];
  skipped: DiscordTemplateSkip[];
}

export const DISCORD_MISSING_PARTS = [
  "everyone",
  "role",
  "category",
  "category_permissions",
  "channel",
  "channel_topic",
  "channel_placement",
  "channel_permissions",
] as const;
export type DiscordMissingPart = (typeof DISCORD_MISSING_PARTS)[number];

export interface DiscordTemplateMissing {
  part: DiscordMissingPart;
  name: string | null;
  /** The command error code of why it is missing. */
  code: string;
}

export interface DiscordTemplateCreated {
  spaceId: string;
  missing: DiscordTemplateMissing[];
}

function text(value: unknown, field: string): string {
  if (typeof value !== "string") throw new BridgeValidationError(`${field} is invalid`);
  return value;
}

function optionalText(value: unknown, field: string): string | null {
  return value === null || value === undefined ? null : text(value, field);
}

function oneOf<T extends string>(value: unknown, allowed: readonly T[], field: string): T {
  const found = allowed.find((candidate) => candidate === value);
  if (found === undefined) throw new BridgeValidationError(`${field} is invalid`);
  return found;
}

function parseChannel(value: unknown): DiscordTemplateChannel {
  const dto = record(value, "Template channel");
  return {
    name: text(dto.name, "Channel name"),
    kind: oneOf(dto.kind, ["text", "voice"] as const, "Channel kind"),
    access: oneOf(dto.access, ["open", "read_only", "private"] as const, "Channel access"),
    topic: optionalText(dto.topic, "Channel topic"),
  };
}

export function parseDiscordTemplatePreview(value: unknown): DiscordTemplatePreview {
  const dto = record(value, "Template preview");
  return {
    code: text(dto.code, "Template code"),
    name: text(dto.name, "Template name"),
    description: optionalText(dto.description, "Template description"),
    roles: array(dto.roles, "Template roles").map((item) => {
      const role = record(item, "Template role");
      const color = role.color;
      if (color !== null && color !== undefined
        && (typeof color !== "number" || !Number.isInteger(color) || color < 0 || color > 0xffffff)) {
        throw new BridgeValidationError("Role colour is invalid");
      }
      if (typeof role.hoist !== "boolean") throw new BridgeValidationError("Role hoist is invalid");
      return { name: text(role.name, "Role name"), color: color ?? null, hoist: role.hoist };
    }),
    uncategorized: array(dto.uncategorized, "Template channels").map(parseChannel),
    categories: array(dto.categories, "Template categories").map((item) => {
      const category = record(item, "Template category");
      return {
        name: text(category.name, "Category name"),
        channels: array(category.channels, "Category channels").map(parseChannel),
      };
    }),
    skipped: array(dto.skipped, "Template skipped").map((item) => {
      const skip = record(item, "Template skip");
      return {
        kind: oneOf(skip.kind, DISCORD_SKIP_KINDS, "Skip kind"),
        subject: optionalText(skip.subject, "Skip subject"),
        details: array(skip.details, "Skip details").map((detail) => text(detail, "Skip detail")),
      };
    }),
  };
}

export function parseDiscordTemplateCreated(value: unknown): DiscordTemplateCreated {
  const dto = record(value, "Template created");
  assertScopedId(dto.spaceId, "Space id");
  return {
    spaceId: dto.spaceId,
    missing: array(dto.missing, "Missing parts").map((item) => {
      const missing = record(item, "Missing part");
      return {
        part: oneOf(missing.part, DISCORD_MISSING_PARTS, "Missing part kind"),
        name: optionalText(missing.name, "Missing part name"),
        code: text(missing.code, "Missing part code"),
      };
    }),
  };
}

export async function discordTemplatePreview(
  link: string,
  acknowledgeIp: boolean,
): Promise<DiscordTemplatePreview> {
  return parseDiscordTemplatePreview(
    await invoke<unknown>("discord_template_preview", { request: { link, acknowledgeIp } }),
  );
}

export async function discordTemplateCreate(code: string, name: string): Promise<DiscordTemplateCreated> {
  return parseDiscordTemplateCreated(await invoke<unknown>("discord_template_create", { code, name }));
}
