// A bot's slash commands in the composer and on its profile card (docs/design/bot-accounts.md,
// "Commands"): the "/" token, the commands it matches grouped by bot, an option form's checks,
// and the invocation a run sends with its readable `/name …` text.

import type { BotCommand, BotCommandOption, BotOptionInput } from "../../../bridge/scopedBotCommandsBridge";

/** A bot of the channel with its commands. */
export interface SlashBot {
  accountId: string;
  name: string;
  commands: readonly BotCommand[];
}

/** One row of the slash menu: a bot's command. */
export interface SlashItem {
  bot: SlashBot;
  command: BotCommand;
}

/** The most rows the slash menu lists. */
export const SLASH_MENU_ROWS = 25;

/**
 * The letters after a "/" that opens the draft, while the command name is still being typed:
 * `null` once there is anything else (a space, a second line), or no "/" first.
 */
export function slashQuery(draft: string): string | null {
  const match = /^\/([a-z0-9_-]{0,32})$/u.exec(draft);
  return match === null ? null : match[1]!;
}

/** The commands `query` names, grouped by bot in the bots' order: a name that starts with it first. */
export function slashItems(bots: readonly SlashBot[], query: string): SlashItem[] {
  const starts: SlashItem[] = [];
  const contains: SlashItem[] = [];
  for (const bot of bots) {
    for (const command of bot.commands) {
      if (command.name.startsWith(query)) starts.push({ bot, command });
      else if (query.length > 0 && command.name.includes(query)) contains.push({ bot, command });
    }
  }
  const byBot = (items: SlashItem[]) => bots.flatMap((bot) => items.filter((item) => item.bot === bot));
  return [...byBot(starts), ...byBot(contains)].slice(0, SLASH_MENU_ROWS);
}

/** Whether this build can run `command`: every option is of a kind it knows. */
export function runnable(command: BotCommand): boolean {
  return command.options.every((option) => option.kind !== "unknown");
}

/** An option form's values: the text each option holds, empty for one left unset. */
export type OptionValues = Readonly<Record<string, string>>;

export type OptionProblem = "required" | "integer" | "number" | "choice" | "boolean";

const INTEGER = /^-?(0|[1-9][0-9]*)$/u;
const NUMBER = /^-?(0|[1-9][0-9]*)(\.[0-9]+)?$/u;

/** What is wrong with one option's value; `null` when it is fine or left unset and optional. */
export function optionProblem(option: BotCommandOption, value: string): OptionProblem | null {
  const trimmed = value.trim();
  if (trimmed.length === 0) return option.required ? "required" : null;
  if (option.choices.length > 0 && !option.choices.some((choice) => choice.value === trimmed)) return "choice";
  switch (option.kind) {
    case "integer":
      return INTEGER.test(trimmed) && Number.isSafeInteger(Number(trimmed)) ? null : "integer";
    case "number":
      return NUMBER.test(trimmed) && Number.isFinite(Number(trimmed)) ? null : "number";
    case "boolean":
      return trimmed === "true" || trimmed === "false" ? null : "boolean";
    default:
      return null;
  }
}

/** Every option's problem, by name; empty when the run can be sent. */
export function formProblems(command: BotCommand, values: OptionValues): Record<string, OptionProblem> {
  const problems: Record<string, OptionProblem> = {};
  for (const option of command.options) {
    const problem = optionProblem(option, values[option.name] ?? "");
    if (problem !== null) problems[option.name] = problem;
  }
  return problems;
}

/** The options a run sends: each one set, in the command's order. */
export function runInputs(command: BotCommand, values: OptionValues): BotOptionInput[] {
  return command.options.flatMap((option) => {
    const value = (values[option.name] ?? "").trim();
    if (value.length === 0 || option.kind === "unknown") return [];
    return [{ name: option.name, kind: option.kind, value }];
  });
}

/**
 * The readable line an older build shows: `/name` and each option set as `name:value`, a user,
 * channel or role by `display` (the name this client shows it by), quoted when it holds a space.
 */
export function fallbackText(
  command: BotCommand,
  values: OptionValues,
  display: (option: BotCommandOption, value: string) => string,
): string {
  const parts = [`/${command.name}`];
  for (const input of runInputs(command, values)) {
    const option = command.options.find((one) => one.name === input.name)!;
    const shown = display(option, input.value);
    parts.push(`${input.name}:${/\s/u.test(shown) ? `"${shown}"` : shown}`);
  }
  return parts.join(" ");
}
