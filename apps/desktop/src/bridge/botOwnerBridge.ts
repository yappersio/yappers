// "My bots": pairing with a bot by code, the bots this account owns, the
// encrypted control channel, and unpairing. Local bots are not part of this
// bridge; they live in the desktop host only.

import { invoke } from "@tauri-apps/api/core";

import { array, record } from "./scopedValidation";

export interface PairedBot {
  account: string;
  name: string | null;
  grantedAtMs: number;
}

export interface BotPairingWords {
  bot: string;
  words: string[];
}

export interface BotOwnerBots {
  bots: PairedBot[];
  pairing: string[];
  confirm: BotPairingWords[];
}

export interface BotPairResult {
  bot: string;
  words: string[];
  state: "paired" | "waiting_approval" | "waiting";
}

export interface BotIssueCode {
  code: string;
  words: string[];
  expiresAtMs: number;
}

function stringList(value: unknown, field: string): string[] {
  return array(value, field).map((item) => {
    if (typeof item !== "string" || item.length === 0) throw new TypeError(`${field} is invalid`);
    return item;
  });
}

function parsePairingWords(value: unknown): BotPairingWords {
  const pair = record(value, "Bot pairing");
  const words = stringList(pair.words, "pairing words");
  if (words.length !== 4) throw new TypeError("Bot pairing words are invalid");
  if (typeof pair.bot !== "string" || pair.bot.length === 0) {
    throw new TypeError("Bot pairing account is invalid");
  }
  return { bot: pair.bot, words };
}

function parseBots(value: unknown): BotOwnerBots {
  const response = record(value, "My bots");
  const bots = array(response.bots, "My bots list").map((item) => {
    const bot = record(item, "My bot");
    if (typeof bot.account !== "string" || typeof bot.grantedAtMs !== "number") {
      throw new TypeError("My bot is invalid");
    }
    return {
      account: bot.account,
      name: typeof bot.name === "string" ? bot.name : null,
      grantedAtMs: bot.grantedAtMs,
    };
  });
  return {
    bots,
    pairing: stringList(response.pairing, "pairing"),
    confirm: array(response.confirm, "confirmations").map(parsePairingWords),
  };
}

function parsePairResult(value: unknown): BotPairResult {
  const result = record(value, "Bot pair result");
  if (
    result.state !== "paired" &&
    result.state !== "waiting_approval" &&
    result.state !== "waiting"
  ) {
    throw new TypeError("Bot pair state is invalid");
  }
  const words = stringList(result.words, "pairing words");
  if (words.length !== 4) throw new TypeError("Bot pairing words are invalid");
  return { bot: String(result.bot ?? ""), words, state: result.state };
}

function parseIssueCode(value: unknown): BotIssueCode {
  const code = record(value, "Bot code");
  if (typeof code.code !== "string" || typeof code.expiresAtMs !== "number") {
    throw new TypeError("Bot code is invalid");
  }
  return {
    code: code.code,
    words: stringList(code.words, "pairing words"),
    expiresAtMs: code.expiresAtMs,
  };
}

export async function botOwnerBots(): Promise<BotOwnerBots> {
  return invoke<unknown>("bot_owner_bots").then(parseBots);
}

export async function botOwnerEnterCode(code: string): Promise<BotPairResult> {
  return invoke<unknown>("bot_owner_enter_code", { code }).then(parsePairResult);
}

export async function botOwnerIssueCode(): Promise<BotIssueCode> {
  return invoke<unknown>("bot_owner_issue_code").then(parseIssueCode);
}

export async function botOwnerConfirm(bot: string): Promise<void> {
  await invoke("bot_owner_confirm", { bot });
}

export async function botOwnerUnpair(bot: string): Promise<void> {
  await invoke("bot_owner_unpair", { bot });
}

export async function botOwnerControl(
  bot: string,
  command: Record<string, unknown>,
): Promise<Record<string, unknown>> {
  const value = await invoke<unknown>("bot_owner_control", { bot, command });
  return record(value, "Bot answer");
}
