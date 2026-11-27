// A bot's slash commands (docs/design/bot-accounts.md, "Commands"): the commands a Space member
// answers, read through the backend (which fetches them first when this device lacks them), and a
// command run in a channel as a structured invocation with its readable `/name …` text.

import { invoke } from "@tauri-apps/api/core";

import { BridgeValidationError } from "./commandErrors";
import { BOT_COMMAND_NAME } from "./scopedMessageDto";
import type { ScopedMessageSentResponse } from "./scopedMessagesBridge";
import { array, assertBoolean, assertClosedValue, assertScopedId, exactKeys, record } from "./scopedValidation";

export const BOT_OPTION_KINDS = ["string", "integer", "number", "boolean", "user", "channel", "role", "unknown"] as const;
export type BotOptionKind = (typeof BOT_OPTION_KINDS)[number];

export interface BotOptionChoice {
  name: string;
  value: string;
}

export interface BotCommandOption {
  name: string;
  description: string;
  /** `unknown` for a kind this build does not know: the command cannot run here. */
  kind: BotOptionKind;
  required: boolean;
  /** When not empty, the option takes one of these values only. */
  choices: BotOptionChoice[];
}

export interface BotCommand {
  name: string;
  description: string;
  options: BotCommandOption[];
}

/** `none`: the member publishes no commands; `notDownloaded`: none of its devices served them now. */
export interface ScopedBotCommands {
  status: "none" | "notDownloaded" | "ready";
  commands: BotCommand[];
}

function name(value: unknown, context: string): string {
  if (typeof value !== "string" || !BOT_COMMAND_NAME.test(value)) {
    throw new BridgeValidationError(`${context} is invalid`);
  }
  return value;
}

function text(value: unknown, context: string): string {
  if (typeof value !== "string" || value.length === 0) throw new BridgeValidationError(`${context} is invalid`);
  return value;
}

function parseChoice(value: unknown): BotOptionChoice {
  const choice = record(value, "Bot option choice");
  exactKeys(choice, ["name", "value"], "Bot option choice");
  return { name: text(choice.name, "Bot option choice name"), value: text(choice.value, "Bot option choice value") };
}

function parseOption(value: unknown): BotCommandOption {
  const option = record(value, "Bot command option");
  exactKeys(option, ["name", "description", "kind", "required", "choices"], "Bot command option");
  assertClosedValue(option.kind, BOT_OPTION_KINDS, "Bot command option kind");
  assertBoolean(option.required, "Bot command option required");
  return {
    name: name(option.name, "Bot command option name"),
    description: text(option.description, "Bot command option description"),
    kind: option.kind as BotOptionKind,
    required: option.required,
    choices: array(option.choices, "Bot command option choices").map(parseChoice),
  };
}

function parseCommand(value: unknown): BotCommand {
  const command = record(value, "Bot command");
  exactKeys(command, ["name", "description", "options"], "Bot command");
  return {
    name: name(command.name, "Bot command name"),
    description: text(command.description, "Bot command description"),
    options: array(command.options, "Bot command options").map(parseOption),
  };
}

export function parseScopedBotCommands(value: unknown): ScopedBotCommands {
  const response = record(value, "Bot commands");
  exactKeys(response, ["status", "commands"], "Bot commands");
  assertClosedValue(response.status, ["none", "notDownloaded", "ready"], "Bot commands status");
  const commands = array(response.commands, "Bot commands").map(parseCommand);
  if (response.status !== "ready" && commands.length > 0) {
    throw new BridgeValidationError("Bot commands are invalid");
  }
  return { status: response.status as ScopedBotCommands["status"], commands };
}

/** The slash commands the member `accountId` of `spaceId` answers. */
export async function scopedBotCommands(spaceId: string, accountId: string): Promise<ScopedBotCommands> {
  assertScopedId(spaceId, "spaceId");
  assertScopedId(accountId, "accountId");
  return parseScopedBotCommands(await invoke<unknown>("scoped_bot_commands", { spaceId, accountId }));
}

/** One option value a member set, as text: see `ScopedBotOptionInput` in the backend. */
export interface BotOptionInput {
  name: string;
  kind: Exclude<BotOptionKind, "unknown">;
  value: string;
}

export interface BotCommandRun {
  spaceId: string;
  channelId: string;
  /** The thread the command runs in, when it is run from one. */
  thread: string | null;
  botAccountId: string;
  name: string;
  options: BotOptionInput[];
  /** The readable `/name …` line an older build shows. */
  text: string;
}

/** Runs a bot's slash command as one message. */
export async function scopedSendBotCommand(run: BotCommandRun): Promise<ScopedMessageSentResponse> {
  assertScopedId(run.spaceId, "spaceId");
  assertScopedId(run.channelId, "channelId");
  if (run.thread !== null) assertScopedId(run.thread, "thread");
  assertScopedId(run.botAccountId, "botAccountId");
  name(run.name, "Bot command name");
  return invoke<ScopedMessageSentResponse>("scoped_send_bot_command", {
    spaceId: run.spaceId,
    channelId: run.channelId,
    ...(run.thread === null ? {} : { thread: run.thread }),
    botAccountId: run.botAccountId,
    name: run.name,
    options: run.options,
    text: run.text,
  });
}
