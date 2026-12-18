import { invoke } from "@tauri-apps/api/core";

import { array, record } from "./scopedValidation";

/** One place or person a permission names; every id is lowercase hex. */
export type McpTarget =
  | { kind: "all_dms" }
  | { kind: "dm"; account: string }
  | { kind: "all_spaces" }
  | { kind: "space"; space: string }
  | { kind: "channel"; space: string; channel: string }
  | { kind: "role"; space: string; role: string }
  | { kind: "person"; account: string }
  | { kind: "owner" };

/** Allowed when some included target matches and no excluded one does; no include is off. */
export interface McpScope {
  include: McpTarget[];
  exclude: McpTarget[];
}

export const MCP_GRANT_KEYS = [
  "read", "wake", "send", "send_file", "yapps", "create_yapp", "owner_read", "owner_reply",
] as const;
export type McpGrantKey = (typeof MCP_GRANT_KEYS)[number];
export type McpGrants = Record<McpGrantKey, McpScope>;

export interface McpSettings {
  history_days: number | null;
  all_channels: boolean;
  extra_channels: string[];
  approval_destructive: boolean;
  grants: McpGrants;
  wake_mentions_only: boolean;
  file_folders: string[];
  create_yapp_ask_first: boolean;
}

export interface McpOwnerPolicy {
  read: McpScope;
  reply: McpScope;
  historyDays: number | null;
  replyAskFirst: boolean;
  myYapps: boolean;
}

export type McpListener =
  | { state: "off" }
  | { state: "listening"; port: number }
  | { state: "down"; error?: string };

export interface McpApproval {
  approval_id: string;
  tool: string;
  targets: Record<string, unknown>;
  reason: unknown;
  created_at_ms: number;
  expires_at_ms: number;
}

export interface McpStatus {
  enabled: boolean;
  tokenCreatedAtMs: number;
  settings: McpSettings;
  account: string | null;
  /** null means the personal grant could not be read. Never edit it as an empty grant. */
  ownerPolicy: McpOwnerPolicy | null;
  badge: boolean;
  url: string | null;
  listener: McpListener;
  approvals: McpApproval[];
}

/** The key is returned only by `enable` and `rotate`; it is never stored. */
export interface McpKey {
  token: string;
  tokenCreatedAtMs: number;
  url: string | null;
  listener: McpListener;
}

/** The switches the owner can set; the backend replaces its settings with these. */
export interface McpSwitches {
  grants: McpGrants;
  wakeMentionsOnly: boolean;
  historyDays: number | null;
  allChannels: boolean;
  approvalDestructive: boolean;
  fileFolders: string[];
  createYappAskFirst: boolean;
  ownerUpdate?: {
    account: string;
    tokenCreatedAtMs: number;
    policy: McpOwnerPolicy;
    replaceUnreadable?: boolean;
  };
}

/** What the bot itself has, for naming its permissions: its Spaces and its friends. */
export interface McpDirectory {
  spaces: {
    id: string;
    name: string;
    channels: { id: string; name: string }[];
    roles: { id: string; name: string }[];
  }[];
  people: { account: string; name: string }[];
}

export interface McpDecision {
  approval_id: string;
  state: "done" | "failed" | "refused" | "cancelled";
}

function text(value: unknown, what: string): string {
  if (typeof value !== "string") throw new TypeError(`Invalid ${what}`);
  return value;
}

function flag(value: unknown, what: string): boolean {
  if (typeof value !== "boolean") throw new TypeError(`Invalid ${what}`);
  return value;
}

function count(value: unknown, what: string): number {
  if (typeof value !== "number" || !Number.isFinite(value)) throw new TypeError(`Invalid ${what}`);
  return value;
}

function strings(value: unknown, what: string): string[] {
  return array(value, what).map((item) => text(item, what));
}

function parseTarget(value: unknown): McpTarget {
  const item = record(value, "AI target");
  switch (item.kind) {
    case "all_dms": return { kind: "all_dms" };
    case "all_spaces": return { kind: "all_spaces" };
    case "owner": return { kind: "owner" };
    case "dm": return { kind: "dm", account: text(item.account, "AI target") };
    case "person": return { kind: "person", account: text(item.account, "AI target") };
    case "space": return { kind: "space", space: text(item.space, "AI target") };
    case "channel":
      return { kind: "channel", space: text(item.space, "AI target"), channel: text(item.channel, "AI target") };
    case "role":
      return { kind: "role", space: text(item.space, "AI target"), role: text(item.role, "AI target") };
    default: throw new TypeError("Invalid AI target");
  }
}

function targets(value: unknown): McpTarget[] {
  return value === undefined || value === null ? [] : array(value, "AI scope").map(parseTarget);
}

function parseScope(value: unknown): McpScope {
  const scope = record(value, "AI scope");
  return { include: targets(scope.include), exclude: targets(scope.exclude) };
}

function parseGrants(value: unknown): McpGrants {
  const grants = record(value, "AI grants");
  const entries = MCP_GRANT_KEYS.map((key) => [key, parseScope(grants[key])] as const);
  return Object.fromEntries(entries) as McpGrants;
}

function parseSettings(value: unknown): McpSettings {
  const settings = record(value, "AI settings");
  const days = settings.history_days;
  return {
    history_days: days === null ? null : count(days, "AI history"),
    all_channels: flag(settings.all_channels, "AI channels"),
    extra_channels: strings(settings.extra_channels, "AI channels"),
    approval_destructive: flag(settings.approval_destructive, "AI approval"),
    grants: parseGrants(settings.grants),
    wake_mentions_only: flag(settings.wake_mentions_only, "AI wake"),
    file_folders: strings(settings.file_folders, "AI folders"),
    create_yapp_ask_first: flag(settings.create_yapp_ask_first, "AI Yapp ask"),
  };
}

function parseOwnerPolicy(value: unknown): McpOwnerPolicy {
  const owner = record(value, "AI personal access");
  return {
    read: parseScope(owner.read),
    reply: parseScope(owner.reply),
    historyDays: owner.historyDays === null ? null : count(owner.historyDays, "AI personal history"),
    replyAskFirst: flag(owner.replyAskFirst, "AI personal approval"),
    myYapps: flag(owner.myYapps, "AI My Yapps"),
  };
}

function parseListener(value: unknown): McpListener {
  const listener = record(value, "AI listener");
  if (listener.state === "off") return { state: "off" };
  if (listener.state === "listening") {
    return { state: "listening", port: count(listener.port, "AI port") };
  }
  if (listener.state === "down") {
    return listener.error === undefined || listener.error === null
      ? { state: "down" } : { state: "down", error: text(listener.error, "AI error") };
  }
  throw new TypeError("Invalid AI listener");
}

function nullableText(value: unknown, what: string): string | null {
  return value === null ? null : text(value, what);
}

function parseApproval(value: unknown): McpApproval {
  const approval = record(value, "AI approval");
  return {
    approval_id: text(approval.approval_id, "AI approval id"),
    tool: text(approval.tool, "AI approval tool"),
    targets: record(approval.targets, "AI approval targets"),
    reason: approval.reason,
    created_at_ms: count(approval.created_at_ms, "AI approval time"),
    expires_at_ms: count(approval.expires_at_ms, "AI approval expiry"),
  };
}

function parseStatus(value: unknown): McpStatus {
  const status = record(value, "AI status");
  return {
    enabled: flag(status.enabled, "AI enabled"),
    tokenCreatedAtMs: count(status.tokenCreatedAtMs, "AI key time"),
    settings: parseSettings(status.settings),
    account: nullableText(status.account, "AI account"),
    ownerPolicy: status.ownerPolicy === null ? null : parseOwnerPolicy(status.ownerPolicy),
    badge: flag(status.badge, "AI badge"),
    url: nullableText(status.url, "AI url"),
    listener: parseListener(status.listener),
    approvals: array(status.approvals, "AI approvals").map(parseApproval),
  };
}

function parseKey(value: unknown): McpKey {
  const key = record(value, "AI key");
  return {
    token: text(key.token, "AI key"),
    tokenCreatedAtMs: count(key.tokenCreatedAtMs, "AI key time"),
    url: nullableText(key.url, "AI url"),
    listener: parseListener(key.listener),
  };
}

export async function localBotMcpStatus(name: string, account: string | null): Promise<McpStatus> {
  return parseStatus(await invoke("local_bot_mcp_status", { name, account }));
}

export async function localBotMcpEnable(name: string): Promise<McpKey> {
  return parseKey(await invoke("local_bot_mcp_enable", { name }));
}

export async function localBotMcpRotate(name: string): Promise<McpKey> {
  return parseKey(await invoke("local_bot_mcp_rotate", { name }));
}

export async function localBotMcpDisable(name: string): Promise<void> {
  await invoke("local_bot_mcp_disable", { name });
}

export async function localBotMcpSet(name: string, switches: McpSwitches): Promise<void> {
  await invoke("local_bot_mcp_set", { name, switches });
}

/** A cancelled picker leaves the current page unchanged. */
export async function localBotMcpFolderPick(name: string): Promise<boolean> {
  const result = record(await invoke("local_bot_mcp_folder_pick", { name }), "AI folder");
  return flag(result.added, "AI folder added");
}

export async function localBotMcpDecide(
  name: string, id: string, approve: boolean,
  labels: { approve: string; cancel: string; recipient: string; draft: string },
): Promise<McpDecision> {
  const result = record(await invoke("local_bot_mcp_decide", { name, id, approve, labels }), "AI decision");
  const state = result.state;
  if (state !== "done" && state !== "failed" && state !== "refused" && state !== "cancelled") {
    throw new TypeError("Invalid AI decision");
  }
  return { approval_id: text(result.approval_id, "AI approval id"), state };
}

export async function localBotMcpAudit(name: string, lines: number, account: string | null): Promise<AuditEntry[]> {
  const result = record(await invoke("local_bot_mcp_audit", { name, lines, account }), "AI activity");
  return array(result.entries, "AI activity").map((value) => {
    const row = record(value, "AI activity entry");
    return {
      timeMs: count(row.timeMs, "AI activity time"),
      what: text(row.what, "AI activity type"),
      result: text(row.result, "AI activity result"),
    };
  });
}

/** The bot's own Spaces (with channels and roles) and friends: what its permissions can name. */
export async function localBotMcpDirectory(name: string): Promise<McpDirectory> {
  const result = record(await invoke("local_bot_mcp_directory", { name }), "Bot directory");
  const named = (value: unknown, id: string, what: string) => {
    const row = record(value, what);
    return { id: text(row[id], what), name: typeof row.name === "string" ? row.name : "" };
  };
  return {
    spaces: array(result.spaces, "Bot Spaces").map((value) => {
      const space = record(value, "Bot Space");
      return {
        id: text(space.space, "Bot Space"),
        name: typeof space.name === "string" ? space.name : "",
        channels: array(space.channels, "Bot channels").map((row) => named(row, "channel", "Bot channel")),
        roles: array(space.roles, "Bot roles").map((row) => named(row, "role", "Bot role")),
      };
    }),
    people: array(result.friends, "Bot friends").map((value) => {
      const row = named(value, "account", "Bot friend");
      return { account: row.id, name: row.name };
    }),
  };
}

export async function aiStopEverywhere(): Promise<{
  stopped: string[];
  failed: { bot: string; code: string }[];
}> {
  const result = record(await invoke("ai_stop_everywhere"), "AI stop");
  return {
    stopped: strings(result.stopped, "AI stop"),
    failed: array(result.failed, "AI stop failures").map((value) => {
      const row = record(value, "AI stop failure");
      return { bot: text(row.bot, "AI stop bot"), code: text(row.code, "AI stop code") };
    }),
  };
}

export interface AuditEntry {
  timeMs: number;
  what: string;
  result: string;
}
