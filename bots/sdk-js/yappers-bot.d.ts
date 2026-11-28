// Type declarations for the dependency-free yappers-server bot SDK.

export const MAX_LINE_BYTES: number;

export interface Space {
  id: string;
  name: string;
}

export interface Author {
  account: string;
  name: string;
  bot: boolean;
}

export interface Attachment {
  name: string;
  size: number;
  mime: string;
}

export interface Message {
  id: string;
  author: Author;
  text: string;
  reply_to: string | null;
  attachments: Attachment[];
  created_at_ms: number;
  [field: string]: unknown;
}

export interface Hello {
  v: 1;
  type: "hello";
  bot: string;
  account: string;
  spaces: Space[];
  [field: string]: unknown;
}

export interface EventBase {
  v: 1;
  type: "event";
  event: string;
  space: string;
  channel: string;
  thread: string | null;
  [field: string]: unknown;
}

/** The message's parsed mentions: account ids, role ids and the Everyone flag. */
export interface Mentions {
  users: string[];
  roles: string[];
  everyone: boolean;
}

export interface MessageCreatedEvent extends EventBase {
  event: "message_created";
  message: Message;
  mentions: Mentions;
  /** Whether the message mentions this bot (a parsed account or one of its roles). */
  mentions_bot: boolean;
}

export interface MessageEditedEvent extends EventBase {
  event: "message_edited";
  message: Message;
  mentions: Mentions;
  mentions_bot: boolean;
}

export interface MessageDeletedEvent extends EventBase {
  event: "message_deleted";
  message_id: string;
}

export interface ReactionEvent extends EventBase {
  event: "reaction_added" | "reaction_removed";
  message_id: string;
  emoji: string;
  account: string;
}

export interface MemberEvent extends EventBase {
  event: "member_joined" | "member_left" | "member_kicked" | "member_banned";
  account: string;
  name: string;
}

export interface ThreadCreatedEvent extends EventBase {
  event: "thread_created";
  thread: string;
  title: string;
  anchor: string;
}

export interface CommandEvent extends EventBase {
  event: "command";
  name: string;
  args: string;
  message: Message;
}

/** One accepted update of a channel Yapp, authored by `sender`. */
export interface YappUpdateEvent extends EventBase {
  event: "yapp_update";
  instance: string;
  sender: string;
  payload: Record<string, unknown>;
  /** This device's local arrival serial. */
  serial: number;
  /** The author's signed sequence for this instance. */
  author_serial: number;
}

export interface PollResults {
  question: string;
  options: Array<{ text: string; count: number }>;
  multiple: boolean;
  total_votes: number;
  ended_at_ms: number | null;
}

/** A poll in a channel the bot can read closed (by its author or its duration). */
export interface PollClosedEvent extends EventBase {
  event: "poll_closed";
  /** The poll message's id. */
  poll: string;
  results: PollResults;
}

export type BotEvent =
  | MessageCreatedEvent
  | MessageEditedEvent
  | MessageDeletedEvent
  | ReactionEvent
  | MemberEvent
  | ThreadCreatedEvent
  | CommandEvent
  | YappUpdateEvent
  | PollClosedEvent;

export type BotEventHandler<T> = (event: T) => void | Promise<void>;

export interface Reply {
  v: 1;
  type: "reply";
  id: string;
  ok: boolean;
  result?: unknown;
  error?: string;
  message?: string;
  [field: string]: unknown;
}

export class BotError extends Error {
  code: string;
  reply?: Reply;
}

export interface Sticker {
  pack: string;
  id: string;
}

export interface SendOptions {
  space: string;
  channel: string;
  text: string;
  thread?: string | null;
  replyTo?: string | null;
  files?: string[];
  sticker?: Sticker;
}

export interface SendResult {
  message_id: string;
}

export interface ReplyTarget {
  space: string;
  channel: string;
  thread?: string | null;
  message: Message;
}

export interface ReactOptions {
  space: string;
  channel: string;
  messageId: string;
  emoji: string;
}

export interface CreateThreadOptions {
  space: string;
  channel: string;
  title: string;
  anchor?: string | null;
  text: string;
}

export interface TimeoutOptions {
  space: string;
  account: string;
  seconds: number;
  reason?: string;
}

export interface KickOptions {
  space: string;
  account: string;
  reason?: string;
}

export interface BanOptions {
  space: string;
  account: string;
  reason?: string;
}

export interface CommandDefinition {
  name: string;
  description: string;
}

export interface ProfileOptions {
  name?: string;
  about?: string;
}

export interface ListMembersOptions {
  space: string;
  after?: string;
  limit?: number;
}

export interface MemberList {
  members: Array<{
    account: string;
    name: string;
    [field: string]: unknown;
  }>;
  next?: string | null;
  [field: string]: unknown;
}

export interface GetMessageOptions {
  space: string;
  channel: string;
  messageId: string;
}

export interface SendYappOptions {
  space: string;
  channel: string;
  /** A catalog app id, or `package:<path to a .xdc>` inside the bot's package. */
  yapp: string;
  /** At most 80 plain characters; the manifest's name when absent. */
  title?: string;
}

export interface SendYappResult {
  instance: string;
}

export interface SendPollOptions {
  space: string;
  channel: string;
  question: string;
  /** Two to ten options. */
  options: string[];
  /** How long the poll runs, in seconds. */
  duration_s: number;
  /** Whether a voter may choose more than one option. */
  multi?: boolean;
}

export interface SendPollResult {
  /** The poll message's id. */
  poll: string;
  message_id: string;
}

export interface SubscribeOptions {
  /** Channel ids or names; absent means every channel the bot can read. */
  channels?: string[];
  /** Event names; absent means every event. */
  events?: string[];
}

export interface SubscriptionResult {
  channels: number | null;
  events: number | null;
}

/** One Yapp instance's handlers, dispatched on `payload.type`. */
export interface YappHandle {
  on(type: string, handler: (payload: Record<string, unknown>, event: YappUpdateEvent) => void | Promise<void>): this;
}

export interface Bot {
  readonly hello: Hello | null;
  readonly name: string | null;
  readonly account: string | null;
  readonly spaces: Space[];

  on(event: "hello", handler: BotEventHandler<Hello>): this;
  on(
    event: "message" | "message_created",
    handler: BotEventHandler<MessageCreatedEvent>
  ): this;
  on(event: "message_edited", handler: BotEventHandler<MessageEditedEvent>): this;
  on(event: "message_deleted", handler: BotEventHandler<MessageDeletedEvent>): this;
  on(
    event: "reaction_added" | "reaction_removed",
    handler: BotEventHandler<ReactionEvent>
  ): this;
  on(
    event: "member_joined" | "member_left" | "member_kicked" | "member_banned",
    handler: BotEventHandler<MemberEvent>
  ): this;
  on(event: "thread_created", handler: BotEventHandler<ThreadCreatedEvent>): this;
  on(event: "command", handler: BotEventHandler<CommandEvent>): this;
  on(event: "yapp_update", handler: BotEventHandler<YappUpdateEvent>): this;
  on(event: "poll_closed", handler: BotEventHandler<PollClosedEvent>): this;
  on(event: string, handler: BotEventHandler<BotEvent | Hello>): this;

  send(options: SendOptions): Promise<SendResult>;
  reply(target: ReplyTarget, text: string): Promise<SendResult>;
  react(options: ReactOptions): Promise<unknown>;
  createThread(options: CreateThreadOptions): Promise<unknown>;
  timeout(options: TimeoutOptions): Promise<unknown>;
  kick(options: KickOptions): Promise<unknown>;
  ban(options: BanOptions): Promise<unknown>;
  registerCommands(commands: CommandDefinition[]): Promise<unknown>;
  setProfile(profile: ProfileOptions): Promise<unknown>;
  listMembers(options: ListMembersOptions): Promise<MemberList>;
  getMessage(options: GetMessageOptions): Promise<Message>;
  /** Post a Yapp into a channel (catalog id or a packaged `.xdc`). */
  sendYapp(options: SendYappOptions): Promise<SendYappResult>;
  /** Write one update into a Yapp as the bot. */
  updateYapp(instance: string, payload: unknown): Promise<unknown>;
  /** Create a native poll. */
  sendPoll(options: SendPollOptions): Promise<SendPollResult>;
  /** Replace this script's event filter; no fields means everything again. */
  subscribe(options?: SubscribeOptions): Promise<SubscriptionResult>;
  /** One Yapp's updates, dispatched on `payload.type`. */
  yapp(instance: string): YappHandle;
  /** The bot's own key-value storage on the server (1 MiB; keys up to 128 bytes). */
  readonly kv: KeyValueStore;
}

export interface KvListOptions {
  prefix?: string;
  after?: string;
  /** At most 200. */
  limit?: number;
}

export interface KvList {
  keys: string[];
  /** Pass as `after` for the next page; null on the last one. */
  next: string | null;
}

export interface KeyValueStore {
  /** The stored value, or null. */
  get(key: string): Promise<unknown>;
  /** Fails with code `quota` past 1 MiB in total, `invalid` past 64 KiB per value. */
  set(key: string, value: unknown): Promise<unknown>;
  delete(key: string): Promise<unknown>;
  list(options?: KvListOptions): Promise<KvList>;
}

export function createBot(): Bot;

export default createBot;
