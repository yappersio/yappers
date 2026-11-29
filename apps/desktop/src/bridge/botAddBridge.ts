// "Add a bot" by code: the card a bot answers before anything is added, and
// the confirmed add request. The backend owns every check; this module only
// validates the shapes the page receives and never sends the request before
// the person pressed Add.

import { invoke } from "@tauri-apps/api/core";

import { array, record } from "./scopedValidation";

export const BOT_ADD_MODES = ["standard", "mirror"] as const;
export type BotAddMode = (typeof BOT_ADD_MODES)[number];

export const BOT_ADD_POLICIES = ["owners", "public"] as const;
export type BotAddPolicy = (typeof BOT_ADD_POLICIES)[number];

export interface BotAddCommand {
  name: string;
  description: string;
}

export interface BotAddPreview {
  bot: string;
  name: string;
  about: string | null;
  avatarPng: string | null;
  automated: boolean;
  commands: BotAddCommand[];
  policy: BotAddPolicy;
  mirrorAllowed: boolean;
}

/** Every closed refusal the bot may answer. */
export const BOT_ADD_OUTCOMES = [
  "joined",
  "already_member",
  "not_allowed",
  "owners_only",
  "unverified",
  "rate_limited",
  "expired",
  "invalid",
  "join_failed",
  "mirror_not_allowed",
  "unknown_code",
  "unavailable",
] as const;
export type BotAddOutcomeCode = (typeof BOT_ADD_OUTCOMES)[number];

export interface BotAddOutcome {
  outcome: BotAddOutcomeCode;
  detail: string;
}

function text(value: unknown, field: string): string {
  if (typeof value !== "string" || value.length === 0) {
    throw new TypeError(`${field} is invalid`);
  }
  return value;
}

function optionalText(value: unknown, field: string): string | null {
  if (value === null) return null;
  return text(value, field);
}

function parseCommands(value: unknown): BotAddCommand[] {
  return array(value, "Bot card commands").map((item) => {
    const command = record(item, "Bot card command");
    return {
      name: text(command.name, "name"),
      description: text(command.description, "description"),
    };
  });
}

function parsePreview(value: unknown): BotAddPreview {
  const response = record(value, "Bot card");
  if (typeof response.automated !== "boolean" || typeof response.mirrorAllowed !== "boolean") {
    throw new TypeError("Bot card flags are invalid");
  }
  const policy = response.policy;
  if (policy !== "owners" && policy !== "public") throw new TypeError("Bot card policy is invalid");
  return {
    bot: text(response.bot, "bot"),
    name: text(response.name, "name"),
    about: optionalText(response.about, "about"),
    avatarPng: optionalText(response.avatarPng, "avatarPng"),
    automated: response.automated,
    commands: parseCommands(response.commands),
    policy,
    mirrorAllowed: response.mirrorAllowed,
  };
}

function parseOutcome(value: unknown): BotAddOutcome {
  const response = record(value, "Bot add answer");
  const outcome = response.outcome;
  if (!BOT_ADD_OUTCOMES.includes(outcome as BotAddOutcomeCode)) {
    throw new TypeError("Bot add answer is invalid");
  }
  return { outcome: outcome as BotAddOutcomeCode, detail: text(response.detail, "detail") };
}

export async function botAddPreview(code: string): Promise<BotAddPreview> {
  return invoke<unknown>("bot_add_preview", { code }).then(parsePreview);
}

export async function botAddRequest(
  code: string,
  spaceId: string,
  mode: BotAddMode,
  expectedBot: string,
): Promise<BotAddOutcome> {
  return invoke<unknown>("bot_add_request", { code, spaceId, mode, expectedBot }).then(
    parseOutcome,
  );
}
