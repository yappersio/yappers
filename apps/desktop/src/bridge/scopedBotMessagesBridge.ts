// A bot's embeds and components (docs/design/bot-accounts.md, "Embeds and components"), as
// `ScopedBotRichDto` in `src-tauri/src/state/scoped_bot_interactions.rs` sends them, and a
// member's press or choice with the bot's answer (`scoped_press_bot_component`).

import { invoke } from "@tauri-apps/api/core";

import { BridgeValidationError } from "./commandErrors";
import { array, assertBoolean, exactKeys, record } from "./scopedValidation";

export interface BotEmbedField {
  name: string;
  value: string;
  inline: boolean;
}

/** An accent index (0 to 7) the look maps to its own colour, or an RGB value. */
export type BotEmbedColor = { kind: "accent"; index: number } | { kind: "rgb"; hex: string };

export interface BotEmbed {
  title?: string;
  description?: string;
  /** An http(s) link: shown, never fetched, opened only through the external-link confirmation. */
  url?: string;
  color?: BotEmbedColor;
  fields: BotEmbedField[];
  footer?: string;
  /** The index of one of the message's own attachments. */
  thumbnail?: number;
  timestampMs?: number;
}

export const BOT_BUTTON_STYLES = ["primary", "secondary", "success", "danger", "link"] as const;
export type BotButtonStyle = (typeof BOT_BUTTON_STYLES)[number];

export interface BotButton {
  style: BotButtonStyle;
  label: string;
  /** Absent only on a link button. */
  customId?: string;
  /** Present only on a link button. */
  url?: string;
  disabled: boolean;
}

export interface BotSelectOption {
  label: string;
  value: string;
  description?: string;
}

export interface BotSelect {
  customId: string;
  placeholder?: string;
  options: BotSelectOption[];
  min: number;
  max: number;
  disabled: boolean;
}

export interface BotComponentRow {
  buttons: BotButton[];
  select?: BotSelect;
}

export interface BotRich {
  embeds: BotEmbed[];
  rows: BotComponentRow[];
}

/** The closed set of codes a press, a choice or a Yapp call fails with. */
export const BOT_CALL_CODES = [
  "unknown_method",
  "invalid_params",
  "forbidden",
  "rate_limited",
  "host_unavailable",
  "timeout",
  "internal",
] as const;
export type BotCallCode = (typeof BOT_CALL_CODES)[number];

/** What a press or choice came to. */
export type BotInteractionResponse =
  | { kind: "ack" }
  | { kind: "ephemeral"; text?: string; embeds: BotEmbed[] }
  | { kind: "failed"; code: BotCallCode };

function text(value: unknown, context: string): string {
  if (typeof value !== "string" || value.length === 0) throw new BridgeValidationError(`${context} is invalid`);
  return value;
}

function optionalText(value: unknown, context: string): string | undefined {
  return value === undefined ? undefined : text(value, context);
}

function small(value: unknown, context: string, max: number): number {
  if (typeof value !== "number" || !Number.isInteger(value) || value < 0 || value > max) {
    throw new BridgeValidationError(`${context} is invalid`);
  }
  return value;
}

/** The latest time a JavaScript `Date` holds; a later embed time is no time at all. */
export const LATEST_EMBED_TIME_MS = 8_640_000_000_000_000;

const OPTIONAL_EMBED_KEYS = ["title", "description", "url", "color", "footer", "thumbnail", "timestampMs"];

function parseColor(value: unknown): BotEmbedColor {
  const color = record(value, "Bot embed colour");
  if (color.kind === "accent") {
    exactKeys(color, ["kind", "index"], "Bot embed colour");
    return { kind: "accent", index: small(color.index, "Bot embed accent", 7) };
  }
  exactKeys(color, ["kind", "hex"], "Bot embed colour");
  if (color.kind !== "rgb" || typeof color.hex !== "string" || !/^#[0-9a-f]{6}$/u.test(color.hex)) {
    throw new BridgeValidationError("Bot embed colour is invalid");
  }
  return { kind: "rgb", hex: color.hex };
}

function parseEmbed(value: unknown): BotEmbed {
  const embed = record(value, "Bot embed");
  exactKeys(
    embed,
    ["fields", ...OPTIONAL_EMBED_KEYS.filter((key) => Object.prototype.hasOwnProperty.call(embed, key))],
    "Bot embed",
  );
  const url = optionalText(embed.url, "Bot embed url");
  if (url !== undefined && !/^https?:\/\/[^\s/]/u.test(url)) {
    throw new BridgeValidationError("Bot embed url is invalid");
  }
  const fields = array(embed.fields, "Bot embed fields").map((value) => {
    const field = record(value, "Bot embed field");
    exactKeys(field, ["name", "value", "inline"], "Bot embed field");
    assertBoolean(field.inline, "Bot embed field inline");
    return {
      name: text(field.name, "Bot embed field name"),
      value: text(field.value, "Bot embed field value"),
      inline: field.inline,
    };
  });
  return {
    ...(embed.title === undefined ? {} : { title: text(embed.title, "Bot embed title") }),
    ...(embed.description === undefined ? {} : { description: text(embed.description, "Bot embed description") }),
    ...(url === undefined ? {} : { url }),
    ...(embed.color === undefined ? {} : { color: parseColor(embed.color) }),
    fields,
    ...(embed.footer === undefined ? {} : { footer: text(embed.footer, "Bot embed footer") }),
    ...(embed.thumbnail === undefined ? {} : { thumbnail: small(embed.thumbnail, "Bot embed thumbnail", 255) }),
    ...(embed.timestampMs === undefined
      ? {}
      : { timestampMs: small(embed.timestampMs, "Bot embed time", LATEST_EMBED_TIME_MS) }),
  };
}

function parseButton(value: unknown): BotButton {
  const button = record(value, "Bot button");
  const optional = ["customId", "url"].filter((key) => Object.prototype.hasOwnProperty.call(button, key));
  exactKeys(button, ["style", "label", "disabled", ...optional], "Bot button");
  if (!BOT_BUTTON_STYLES.includes(button.style as BotButtonStyle)) {
    throw new BridgeValidationError("Bot button style is invalid");
  }
  assertBoolean(button.disabled, "Bot button disabled");
  const style = button.style as BotButtonStyle;
  const url = optionalText(button.url, "Bot button url");
  const customId = optionalText(button.customId, "Bot button custom id");
  if (style === "link" ? url === undefined || !/^https?:\/\/[^\s/]/u.test(url) : customId === undefined) {
    throw new BridgeValidationError("Bot button is invalid");
  }
  return {
    style,
    label: text(button.label, "Bot button label"),
    ...(customId === undefined ? {} : { customId }),
    ...(url === undefined ? {} : { url }),
    disabled: button.disabled,
  };
}

function parseSelect(value: unknown): BotSelect {
  const select = record(value, "Bot select");
  const optional = Object.prototype.hasOwnProperty.call(select, "placeholder") ? ["placeholder"] : [];
  exactKeys(select, ["customId", "options", "min", "max", "disabled", ...optional], "Bot select");
  assertBoolean(select.disabled, "Bot select disabled");
  const options = array(select.options, "Bot select options").map((value) => {
    const option = record(value, "Bot select option");
    const described = Object.prototype.hasOwnProperty.call(option, "description") ? ["description"] : [];
    exactKeys(option, ["label", "value", ...described], "Bot select option");
    return {
      label: text(option.label, "Bot select option label"),
      value: text(option.value, "Bot select option value"),
      ...(option.description === undefined ? {} : { description: text(option.description, "Bot select option description") }),
    };
  });
  const max = small(select.max, "Bot select max", options.length);
  const min = small(select.min, "Bot select min", max);
  return {
    customId: text(select.customId, "Bot select custom id"),
    ...(select.placeholder === undefined ? {} : { placeholder: text(select.placeholder, "Bot select placeholder") }),
    options,
    min,
    max,
    disabled: select.disabled,
  };
}

/**
 * A message's embeds: one that does not read (a time past what a reader can show, a hostile
 * shape) is left out and the others stay, so one bad card never costs its message.
 */
export function parseBotEmbeds(value: unknown): BotEmbed[] {
  return array(value, "Bot embeds").flatMap((embed) => {
    try {
      return [parseEmbed(embed)];
    } catch {
      return [];
    }
  });
}

export function parseBotRich(value: unknown): BotRich {
  const rich = record(value, "Bot message");
  exactKeys(rich, ["embeds", "rows"], "Bot message");
  return {
    embeds: parseBotEmbeds(rich.embeds),
    rows: array(rich.rows, "Bot component rows").map((value) => {
      const row = record(value, "Bot component row");
      const selected = Object.prototype.hasOwnProperty.call(row, "select") ? ["select"] : [];
      exactKeys(row, ["buttons", ...selected], "Bot component row");
      return {
        buttons: array(row.buttons, "Bot buttons").map(parseButton),
        ...(row.select === undefined ? {} : { select: parseSelect(row.select) }),
      };
    }),
  };
}

export function parseBotInteractionResponse(value: unknown): BotInteractionResponse {
  const response = record(value, "Bot interaction answer");
  switch (response.kind) {
    case "ack":
      exactKeys(response, ["kind"], "Bot interaction answer");
      return { kind: "ack" };
    case "ephemeral": {
      const keys = Object.prototype.hasOwnProperty.call(response, "text") ? ["kind", "text", "embeds"] : ["kind", "embeds"];
      exactKeys(response, keys, "Bot interaction answer");
      return {
        kind: "ephemeral",
        ...(response.text === undefined ? {} : { text: text(response.text, "Bot ephemeral text") }),
        embeds: parseBotEmbeds(response.embeds),
      };
    }
    case "failed":
      exactKeys(response, ["kind", "code"], "Bot interaction answer");
      if (!BOT_CALL_CODES.includes(response.code as BotCallCode)) {
        throw new BridgeValidationError("Bot interaction code is invalid");
      }
      return { kind: "failed", code: response.code as BotCallCode };
    default:
      throw new BridgeValidationError("Bot interaction answer is invalid");
  }
}

/** Presses a button (`values` empty) or chooses from a select menu of a bot's message. */
export async function scopedPressBotComponent(
  spaceId: string,
  channelId: string,
  createOperationId: string,
  customId: string,
  values: readonly string[],
): Promise<BotInteractionResponse> {
  return parseBotInteractionResponse(
    await invoke<unknown>("scoped_press_bot_component", {
      spaceId,
      channelId,
      createOperationId,
      customId,
      values: [...values],
    }),
  );
}
