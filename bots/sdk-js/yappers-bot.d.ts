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
  /** How many jobs an earlier run declared (the SDK declares again when this is above 0). */
  declared_crons?: number;
  [field: string]: unknown;
}

/** One Space or group in a lifecycle event. */
export interface LifecycleSpace {
  id: string;
  name: string | null;
  group?: boolean;
}

/** Once per script run: events are live and the network is up (or 30 s passed without it). */
export interface ReadyEvent {
  v: 1;
  type: "event";
  event: "ready";
  /** Spaces this device holds. */
  spaces: LifecycleSpace[];
  /** Spaces the account is in that this device is still fetching. */
  syncing: LifecycleSpace[];
  online: boolean;
  [field: string]: unknown;
}

export interface SpaceLifecycleEvent {
  v: 1;
  type: "event";
  event: "space_joined" | "space_synced" | "space_left";
  space: string;
  name: string | null;
  group: boolean;
  /** `space_joined`: whether this device already holds the Space. */
  synced?: boolean;
  /** `space_left`: the bot left, was banned (when it can still read the ban list), or removed. */
  reason?: "left" | "banned" | "removed";
  [field: string]: unknown;
}

/** The script is being stopped; the bot exits after its handlers or `grace_ms`. */
export interface StopEvent {
  v: 1;
  type: "event";
  event: "stop";
  grace_ms: number;
  [field: string]: unknown;
}

/** A scheduled job is due. */
export interface TickEvent {
  v: 1;
  type: "event";
  event: "tick";
  name: string;
  /** The tick's id, answered by `tick_done` (the SDK does it). */
  tick: string;
  scheduled_at_ms: number;
  /** Due times this tick also stands for (missed while down or while the last run ran). */
  missed: number;
  [field: string]: unknown;
}

/** What happens to runs missed while the bot was down or the previous run was still going. */
export type MissedPolicy = "skip" | "once" | "all";

/** When a job runs: an interval (`5m`, `1h30m`, `1d`; at least a minute) or a cron expression. */
export interface CronSpec {
  every?: string;
  cron?: string;
  /** `UTC` (default) or a fixed offset such as `+03:00`. */
  tz?: string;
  missed?: MissedPolicy;
}

export interface CronJob extends CronSpec {
  name: string;
  run: (tick: TickEvent) => void | Promise<void>;
}

export interface CronListing {
  jobs: Array<{
    name: string;
    every?: string;
    cron?: string;
    tz: string;
    missed: MissedPolicy;
    declared: boolean;
    next_ms: number;
    last_scheduled_ms: number | null;
    last_run_ms: number | null;
    last_result: string | null;
    last_duration_ms: number | null;
    running: boolean;
  }>;
  max_jobs: number;
}

export interface CreateBotOptions {
  /** Jobs declared at start; they replace what an earlier run declared. */
  crons?: CronJob[];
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
  /** The sender's per-instance keyed address, the page's `webxdc.selfAddr`. */
  sender_addr: string;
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
  | PollClosedEvent
  | InteractionEvent;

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

/** An embed's colour: an accent index 0 to 7, `#rrggbb`, or a 0xRRGGBB number. */
export type EmbedColor = number | string;

export interface EmbedField {
  name: string;
  value: string;
  inline?: boolean;
}

/** One embed card. A thumbnail names one of the message's own attachments by index. */
export interface Embed {
  title?: string;
  description?: string;
  url?: string;
  color?: EmbedColor;
  fields?: EmbedField[];
  footer?: string;
  thumbnail?: number;
  timestamp_ms?: number;
}

export type ButtonStyle =
  | "primary"
  | "secondary"
  | "success"
  | "danger"
  | "link"
  | number;

export interface Button {
  style?: ButtonStyle;
  label: string;
  custom_id?: string;
  url?: string;
  disabled?: boolean;
}

export interface SelectOption {
  label: string;
  value: string;
  description?: string;
}

export interface Select {
  custom_id: string;
  placeholder?: string;
  options: SelectOption[];
  min?: number;
  max?: number;
  disabled?: boolean;
}

/** A row holds up to five buttons, or exactly one select menu. */
export interface ComponentRow {
  buttons?: Button[];
  select?: Select;
}

export interface SendOptions {
  space: string;
  channel: string;
  text: string;
  thread?: string | null;
  replyTo?: string | null;
  files?: string[];
  sticker?: Sticker;
  embeds?: Embed[];
  components?: ComponentRow[];
  /** With `replyTo` a recent command invocation: the invoker alone gets it (as a DM). */
  ephemeral?: boolean;
}

export interface EditOptions {
  text: string;
  embeds?: Embed[];
  components?: ComponentRow[];
}

export interface SendResult {
  message_id: string;
  /** Edits this message, replacing its text and rich parts. */
  edit(changes: EditOptions): Promise<unknown>;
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

export interface GetMemberOptions {
  space: string;
  account: string;
}

export interface Member {
  member: {
    account: string;
    name: string;
    owner: boolean;
    admin: boolean;
    roles: string[];
    bot: boolean;
  };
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
  /** The create operation id of the message that carries the Yapp. */
  message_id?: string;
  /** The bot's own keyed address in this Yapp, as `yapp_update` names senders (`sender_addr`). */
  self_addr?: string;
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

/** One Yapp instance's handlers, dispatched on `payload.type`, and its host methods. */
export interface YappHandle {
  on(type: string, handler: (payload: Record<string, unknown>, event: YappUpdateEvent) => void | Promise<void>): this;
  /** Answers `webxdc.host.call(method, params)` for this instance. */
  handle(
    method: string,
    handler: (interaction: Interaction) => void | Promise<void>,
    options?: YappMethodOptions
  ): this;
}

/** The optional params schema of a Yapp method: JSON-schema-like and closed by default. */
export interface YappParamSchema {
  type?: "object";
  properties?: Record<string, { type: string }>;
  required?: string[];
  additionalProperties?: boolean;
}

export interface YappMethodOptions {
  /** Role ids any one of which the caller must hold. */
  roles?: string[];
  params?: YappParamSchema;
  cooldownMs?: number;
}

export interface InteractionEvent extends EventBase {
  event: "interaction";
  kind: "component" | "yapp_call";
  call_id: string;
  sender: string;
  sender_device: string;
  sender_addr?: string;
  roles: string[];
  message: string;
  custom_id?: string;
  values?: string[];
  instance?: string;
  method?: string;
  params?: unknown;
}

/** One verified interaction; answer once with ack, reply, result or error. */
export interface Interaction {
  readonly event: InteractionEvent;
  readonly kind: "component" | "yapp_call";
  readonly space: string;
  readonly channel: string;
  readonly callId: string;
  readonly sender: string;
  readonly senderAddr?: string;
  readonly senderDevice: string;
  readonly roles: string[];
  readonly message: string;
  readonly customId?: string;
  readonly values?: string[];
  readonly instance?: string;
  readonly method?: string;
  readonly params?: unknown;
  ack(): Promise<unknown>;
  reply(options: { ephemeral?: string | { text?: string; embeds?: Embed[] } }): Promise<unknown>;
  result(value: unknown): Promise<unknown>;
  error(code: string): Promise<unknown>;
}

export interface BotMethodCounts {
  calls: number;
  refused: number;
  rate_limited: number;
}

export interface BotInteractionStatus {
  received: number;
  delivered: number;
  replied: number;
  timed_out: number;
  refused: Record<string, number>;
  methods: Record<string, BotMethodCounts>;
}

export interface BotStatus {
  running: boolean;
  starts: number;
  droppedEvents: number;
  requests: number;
  p50Ms: number | null;
  p95Ms: number | null;
  stopFailures: number;
  commands: string[];
  interactions: BotInteractionStatus;
  [field: string]: unknown;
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
  on(event: "interaction", handler: (interaction: Interaction) => void | Promise<void>): this;
  on(event: "ready", handler: BotEventHandler<ReadyEvent>): this;
  on(
    event: "space_joined" | "space_synced" | "space_left",
    handler: BotEventHandler<SpaceLifecycleEvent>
  ): this;
  on(event: "stop", handler: BotEventHandler<StopEvent>): this;
  /** Every tick (a job's own `run` gets it first). */
  on(event: "tick", handler: BotEventHandler<TickEvent>): this;
  on(event: string, handler: BotEventHandler<BotEvent | Hello>): this;

  /** Schedules a job at runtime: `"5m"`, `"0 9 * * *"` or a {@link CronSpec}. */
  cron(
    name: string,
    spec: string | CronSpec,
    run: (tick: TickEvent) => void | Promise<void>
  ): Promise<{ name: string; next_ms: number }>;
  removeCron(name: string): Promise<{ removed: boolean }>;
  crons(): Promise<CronListing>;

  send(options: SendOptions): Promise<SendResult>;
  /** Edits a message by its ids. */
  editMessage(options: {
    space: string;
    channel: string;
    messageId: string;
    text: string;
    embeds?: Embed[];
    components?: ComponentRow[];
  }): Promise<unknown>;
  /** Handles a component whose custom id starts with `prefix`. */
  onComponent(prefix: string, handler: (interaction: Interaction) => void | Promise<void>): this;
  /** True the first time this call id is seen within the last 1024, false after. */
  dedupe(callId: string): boolean;
  /** The host's counters: received, delivered, replied, timed out, refusals and methods. */
  status(): Promise<BotStatus>;
  reply(target: ReplyTarget, text: string): Promise<SendResult>;
  react(options: ReactOptions): Promise<unknown>;
  createThread(options: CreateThreadOptions): Promise<unknown>;
  timeout(options: TimeoutOptions): Promise<unknown>;
  kick(options: KickOptions): Promise<unknown>;
  ban(options: BanOptions): Promise<unknown>;
  registerCommands(commands: CommandDefinition[]): Promise<unknown>;
  setProfile(profile: ProfileOptions): Promise<unknown>;
  listMembers(options: ListMembersOptions): Promise<MemberList>;
  /** One member of a Space now (owner and admin flags, role ids); rejects `not_found`. */
  getMember(options: GetMemberOptions): Promise<Member>;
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
  /** The bot's own key-value storage on the server (256 MiB by default; keys up to 128 bytes). */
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
  /** Fails with code `quota` past the bot's total (or a full disk), `invalid` past 64 KiB per value. */
  set(key: string, value: unknown): Promise<unknown>;
  delete(key: string): Promise<unknown>;
  list(options?: KvListOptions): Promise<KvList>;
}

export function createBot(options?: CreateBotOptions): Bot;

export default createBot;
