import { invoke } from "@tauri-apps/api/core";

import { array, record } from "./scopedValidation";

export interface LocalBot {
  name: string;
  status: {
    account: string;
    script: "script" | "package" | null;
    running: boolean;
    shouldRun: boolean;
  } | null;
}

export interface PendingOwner {
  account: string;
  words: string;
}

type LocalCommand =
  | { kind: "start" | "stop" | "restart" | "owner_list" }
  | { kind: "logs_tail"; lines: number }
  | { kind: "join_space"; invite: string; mode: "standard" | "mirror" };

function text(value: unknown): string {
  if (typeof value !== "string" || !value) throw new TypeError("Invalid bot text");
  return value;
}

function flag(value: unknown): boolean {
  if (typeof value !== "boolean") throw new TypeError("Invalid bot flag");
  return value;
}

function parseStatus(value: unknown): LocalBot["status"] {
  if (value === null) return null;
  const status = record(value, "Bot status");
  if (status.error !== undefined) return null;
  const script = status.script === null ? null : record(status.script, "Bot script").kind;
  if (script !== null && script !== "script" && script !== "package") {
    throw new TypeError("Invalid bot script");
  }
  return {
    account: text(status.account),
    script,
    running: flag(record(status.host, "Bot host").running),
    shouldRun: flag(status.shouldRun),
  };
}

export async function localBotList(): Promise<LocalBot[]> {
  const result = record(await invoke("local_bot_list"), "Local bots");
  return array(result.bots, "Local bots").map((item) => {
    const bot = record(item, "Local bot");
    return { name: text(bot.name), status: parseStatus(bot.status) };
  });
}

export async function localBotCreate(name: string): Promise<void> {
  await invoke("local_bot_create", { name });
}

export async function localBotControl(name: string, command: LocalCommand) {
  return record(await invoke("local_bot_control", { name, command }), "Local bot answer");
}

export async function localBotLogs(name: string): Promise<string[]> {
  const result = await localBotControl(name, { kind: "logs_tail", lines: 100 });
  return array(result.lines, "Bot logs").map((line) => {
    if (typeof line !== "string") throw new TypeError("Invalid bot log");
    return line;
  });
}

export async function localBotPendingOwners(name: string): Promise<PendingOwner[]> {
  const result = await localBotControl(name, { kind: "owner_list" });
  return array(result.pending, "Owner requests").map((item) => {
    const request = record(item, "Owner request");
    return { account: text(request.account), words: text(request.words) };
  });
}

// The native host alone picks files and confirms package contents.
export async function localBotScriptPick(name: string): Promise<boolean> {
  return flag(record(await invoke("local_bot_script_pick", { name }), "Script").set);
}

export async function localBotInstall(name: string, source: string): Promise<boolean> {
  return flag(record(await invoke("local_bot_install", { name, source }), "Package").installed);
}

export async function localBotPairCode(name: string): Promise<string | null> {
  const result = record(await invoke("local_bot_pair_code", { name }), "Pairing");
  if (!flag(result.shown)) return null;
  // The operator response also contains server CLI instructions in English.
  const code = text(result.text).split(/\r?\n/).find((line) => /^yappers-bot-pair:[\w-]+$/.test(line));
  return text(code);
}

export async function localBotOwnerApprove(name: string, account: string): Promise<boolean> {
  return flag(record(await invoke("local_bot_owner_approve", { name, account }), "Approval").approved);
}

export async function localBotDelete(name: string): Promise<void> {
  await invoke("local_bot_delete", { name });
}
