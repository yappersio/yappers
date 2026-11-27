// The Space word filter and its review queue for the scoped preview backend (test round 1, T34): the
// five commands of `src/bridge/scopedWordFilterBridge.ts` (`scoped_word_filter`,
// `scoped_set_word_filter`, `scoped_held_messages`, `scoped_approve_message`,
// `scoped_check_outgoing_text`) over one rule per Space that the commands really change, and the
// three message commands it changes the meaning of (`scoped_send_message`, `scoped_edit_message`,
// `scoped_channel_messages`).
//
// It keeps the rules the UI shows, with a simple matcher in place of the backend's folding: an entry
// matches a whole word, or a word's start (`prefix`), after case and accents are folded; the built-in
// lists hold a couple of mild stand-in words each (the real lists live in `crates/hub-app/data`).
// A block match refuses a send with `scoped_word_filter_blocked`; a hold match sends the message with
// a `review` (shown to its author and to holders of `moderate_messages`, gone after the hold days);
// a mask match shows `***` in every message. Setting the filter and reviewing need
// `moderate_messages`; an approval of a revision that waits no more is `scoped_not_found`.
//
// `preview_hold_message` is preview only (the console, a scenario's steps): another member's message
// arrives held, as the word filter of a member's device would hold it.

import { refuse, scope } from "./scoped-context.mjs";
import { channelModeFor } from "./scoped-state.mjs";

const DAY_MS = 24 * 60 * 60 * 1_000;
const MAX_ENTRIES = 1_000;
const ENTRY_BYTES = 64;
const MAX_HOLD_DAYS = 90;
const DEFAULT_HOLD_DAYS = 7;
const MAX_HELD = 200;
const LISTS = ["english", "turkish"];
const ACTIONS = ["mask", "hold", "block"];
/** The mild stand-ins for the built-in lists' words. */
const PRESET_WORDS = { english: ["darn", "heck"], turkish: ["lanet"] };

const UTF8 = new TextEncoder();

function fold(text) {
  return text
    .normalize("NFD")
    .replace(/[\u0300-\u036f]/gu, "")
    .replace(/\u0131/gu, "i")
    .toLowerCase();
}

function entryLabel(entry) {
  return entry.matchMode === "prefix" ? `${entry.text}*` : entry.text;
}

function validEntry(entry) {
  return (
    typeof entry.text === "string" &&
    UTF8.encode(entry.text).length <= ENTRY_BYTES &&
    entry.text.trim() === entry.text &&
    !/[\p{Cc}*]/u.test(entry.text) &&
    /[\p{Alphabetic}\p{N}]/u.test(entry.text) &&
    ["word", "prefix"].includes(entry.matchMode) &&
    ACTIONS.includes(entry.action)
  );
}

/** The matches of `rule` in `text`: `{ label, action, start, end }`, in the order found. */
function matchesOf(rule, text) {
  const folded = fold(text);
  const found = [];
  const tokens = [...folded.matchAll(/[\p{L}\p{N}]+/gu)];
  for (const token of tokens) {
    for (const entry of rule.entries) {
      const word = fold(entry.text);
      const hit = entry.matchMode === "prefix" ? token[0].startsWith(word) : token[0] === word;
      if (hit) {
        found.push({
          label: entryLabel(entry),
          action: entry.action,
          start: token.index,
          end: token.index + token[0].length,
        });
      }
    }
    for (const preset of rule.presets) {
      if (PRESET_WORDS[preset.list]?.includes(token[0])) {
        found.push({
          label: token[0],
          action: preset.action,
          start: token.index,
          end: token.index + token[0].length,
        });
      }
    }
  }
  return found;
}

function labelsOf(matches, action) {
  return [...new Set(matches.filter((match) => match.action === action).map((match) => match.label))];
}

/** `text` with every masked match shown as `***` (only where folding kept the length). */
function masked(rule, text) {
  if (fold(text).length !== text.length) return text;
  const spans = matchesOf(rule, text)
    .filter((match) => match.action === "mask")
    .sort((left, right) => right.start - left.start);
  let out = text;
  for (const span of spans) out = `${out.slice(0, span.start)}***${out.slice(span.end)}`;
  return out;
}

export function wordFilterHandlers(context, messages) {
  const rules = new Map();
  const automodRules = new Map();
  const AUTOMOD_OFF = {
    linkMode: "off",
    linkAction: "hold",
    linkExemptRole: null,
    linkDomains: [],
    mentionLimit: 0,
    mentionAction: "hold",
    repeatCount: 0,
    repeatWindowSeconds: 0,
    rateCount: 0,
    exemptRoles: [],
  };

  function ruleOf(spaceId) {
    if (!rules.has(spaceId)) rules.set(spaceId, { entries: [], presets: [], holdDays: DEFAULT_HOLD_DAYS });
    return rules.get(spaceId);
  }

  function canModerate(space) {
    return holds(space, "moderate_messages");
  }

  function holds(space, permission) {
    try {
      context.requirePermission(space, permission);
      return true;
    } catch {
      return false;
    }
  }

  function readableTextChannel(args) {
    const space = context.memberSpace(args.spaceId);
    const channel = context.channel(space, args.channelId);
    if (channelModeFor(space, channel, context.localAccountId()) === null) {
      refuse("scoped_no_channel_access");
    }
    return { space, channel };
  }

  /** The held revision a message shows the local account, if it may see it. */
  function visibleTo(space, message) {
    if (message.review === null || message.review === undefined) return true;
    if (message.review.expiresAtMs <= Date.now()) return false;
    return message.authorAccountId === context.localAccountId() || canModerate(space);
  }

  /** A page as the local account reads it: held messages only where it may see them, masks applied. */
  function readable(args, page) {
    const space = context.memberSpace(args.spaceId);
    const rule = ruleOf(space.spaceId);
    return {
      ...page,
      messages: page.messages
        .filter((message) => visibleTo(space, message))
        .map((message) =>
          message.content.kind === "available" && message.content.text !== null
            ? { ...message, content: { ...message.content, text: masked(rule, message.content.text) } }
            : message,
        ),
    };
  }

  function screen(space, text) {
    const matches = matchesOf(ruleOf(space.spaceId), text);
    return {
      blocked: labelsOf(matches, "block"),
      held: labelsOf(matches, "hold"),
      blockedReasons: [],
      heldReasons: [],
    };
  }

  function holdMessage(space, message, entries) {
    message.review = {
      revisionOperationId: context.nextId("revision"),
      entries,
      reasons: [],
      expiresAtMs: message.createdAtMs + ruleOf(space.spaceId).holdDays * DAY_MS,
    };
  }

  function sameParts(left, right) {
    return JSON.stringify(left) === JSON.stringify(right);
  }

  return {
    ...messages,

    scoped_word_filter(args) {
      const space = context.memberSpace(args.spaceId);
      const rule = ruleOf(space.spaceId);
      return {
        entries: rule.entries.map((entry) => ({ ...entry })),
        presets: rule.presets.map((preset) => ({ ...preset })),
        holdDays: rule.holdDays,
        canModerate: canModerate(space),
      };
    },

    scoped_set_word_filter(args) {
      const space = context.memberSpace(args.spaceId);
      context.requirePermission(space, "moderate_messages");
      const entries = args.entries ?? [];
      const presets = args.presets ?? [];
      if (
        entries.length > MAX_ENTRIES ||
        !entries.every(validEntry) ||
        !presets.every((preset) => LISTS.includes(preset.list) && ACTIONS.includes(preset.action)) ||
        new Set(presets.map((preset) => preset.list)).size !== presets.length ||
        !Number.isInteger(args.holdDays) ||
        args.holdDays < 1 ||
        args.holdDays > MAX_HOLD_DAYS
      ) {
        refuse("scoped_invalid_input");
      }
      const current = ruleOf(space.spaceId);
      const nextPresets = [...presets].sort(
        (left, right) => LISTS.indexOf(left.list) - LISTS.indexOf(right.list),
      );
      const operationIds = [];
      const settingsNow = { presets: current.presets, holdDays: current.holdDays };
      if (!sameParts(settingsNow, { presets: nextPresets, holdDays: args.holdDays })) {
        operationIds.push(context.nextId("word-filter-settings"));
      }
      if (!sameParts(current.entries, entries)) operationIds.push(context.nextId("word-filter-entries"));
      rules.set(space.spaceId, {
        entries: entries.map((entry) => ({ ...entry })),
        presets: nextPresets.map((preset) => ({ ...preset })),
        holdDays: args.holdDays,
      });
      if (operationIds.length > 0) context.invalidate(scope.space(space.spaceId));
      return { operationIds };
    },

    scoped_automod(args) {
      const space = context.memberSpace(args.spaceId);
      const rule = automodRules.get(space.spaceId) ?? AUTOMOD_OFF;
      return { ...rule, linkDomains: [...rule.linkDomains], exemptRoles: [...rule.exemptRoles], canModerate: canModerate(space) };
    },

    scoped_set_automod(args) {
      const space = context.memberSpace(args.spaceId);
      context.requirePermission(space, "moderate_messages");
      const rule = args.rule ?? {};
      if (
        !["off", "blockAll", "allow", "block"].includes(rule.linkMode) ||
        !["hold", "block"].includes(rule.linkAction) ||
        !["hold", "block"].includes(rule.mentionAction) ||
        !Array.isArray(rule.linkDomains) ||
        rule.linkDomains.length > 200 ||
        !Array.isArray(rule.exemptRoles) ||
        rule.exemptRoles.length > 8
      ) {
        refuse("scoped_invalid_input");
      }
      const current = automodRules.get(space.spaceId) ?? AUTOMOD_OFF;
      const next = {
        linkMode: rule.linkMode,
        linkAction: rule.linkAction,
        linkExemptRole: rule.linkExemptRole ?? null,
        linkDomains: [...rule.linkDomains].sort(),
        mentionLimit: Number(rule.mentionLimit ?? 0),
        mentionAction: rule.mentionAction,
        repeatCount: Number(rule.repeatCount ?? 0),
        repeatWindowSeconds: Number(rule.repeatWindowSeconds ?? 0),
        rateCount: Number(rule.rateCount ?? 0),
        exemptRoles: [...rule.exemptRoles].sort(),
      };
      automodRules.set(space.spaceId, next);
      const operationIds = sameParts(current, next) ? [] : [context.nextId("automod")];
      if (operationIds.length > 0) context.invalidate(scope.space(space.spaceId));
      return { operationIds };
    },

    scoped_held_messages(args) {
      const space = context.memberSpace(args.spaceId);
      context.requirePermission(space, "moderate_messages");
      const held = [];
      for (const channel of space.channels) {
        if (channel.channelType !== "text") continue;
        if (channelModeFor(space, channel, context.localAccountId()) === null) continue;
        for (const message of channel.messages) {
          if (message.review != null && visibleTo(space, message)) {
            held.push({ channelId: channel.channelId, message });
          }
        }
      }
      held.sort((left, right) => right.message.createdAtMs - left.message.createdAtMs);
      return { messages: held.slice(0, MAX_HELD) };
    },

    scoped_approve_message(args) {
      const { space, channel } = readableTextChannel(args);
      context.requirePermission(space, "moderate_messages");
      const message = channel.messages.find(
        (candidate) => candidate.createOperationId === args.createOperationId,
      );
      if (
        message === undefined ||
        message.review == null ||
        message.review.revisionOperationId !== args.revisionOperationId
      ) {
        refuse("scoped_not_found");
      }
      message.review = null;
      context.invalidate(scope.channel(space.spaceId, channel.channelId));
      return { operationId: context.nextId("approval") };
    },

    scoped_check_outgoing_text(args) {
      const space = context.memberSpace(args.spaceId);
      return screen(space, typeof args.text === "string" ? args.text : "");
    },

    // Preview only: another member's message arrives held, as a member's own device would hold it.
    preview_hold_message(args) {
      const { space, channel } = readableTextChannel(args);
      const author = space.members.find((member) => member.accountId === args.authorAccountId);
      if (author === undefined) refuse("scoped_not_member");
      const message = {
        messageId: context.nextId("message"),
        createOperationId: context.nextId("operation"),
        authorAccountId: author.accountId,
        authorDeviceId: context.localDeviceId(),
        createdAtMs: args.createdAtMs ?? Date.now(),
        edited: false,
        content: { kind: "available", text: args.text, attachments: [], gif: null, gifInvalid: false, sticker: null },
        delivery: author.accountId === context.localAccountId() ? "sent" : null,
        reactions: [],
        pinned: false,
        blockedAuthor: false,
        newcomer: false, roleMention: false,
        replyTo: null,
        review: null,
      };
      holdMessage(space, message, args.entries ?? []);
      channel.messages.push(message);
      channel.messages.sort((left, right) => left.createdAtMs - right.createdAtMs);
      context.invalidate(scope.channel(space.spaceId, channel.channelId));
      return { messageId: message.messageId, operationId: message.createOperationId };
    },

    // The messages a device reads: held ones only for their author and moderators, masks applied.
    async scoped_channel_messages(args) {
      return readable(args, await messages.scoped_channel_messages(args));
    },
    async scoped_channel_messages_around(args) {
      return readable(args, await messages.scoped_channel_messages_around(args));
    },

    // A send the filter blocks is refused whichever command it comes through; one it holds is sent held.
    async scoped_send_message(args) {
      const space = context.memberSpace(args.spaceId);
      const verdict = typeof args.text === "string" ? screen(space, args.text) : { blocked: [], held: [], blockedReasons: [], heldReasons: [] };
      if (verdict.blocked.length > 0) refuse("scoped_word_filter_blocked");
      const sent = await messages.scoped_send_message(args);
      if (verdict.held.length > 0) {
        const channel = context.channel(space, args.channelId);
        const message = channel.messages.find((candidate) => candidate.messageId === sent.messageId);
        if (message !== undefined) holdMessage(space, message, verdict.held);
      }
      return sent;
    },

    async scoped_edit_message(args) {
      const space = context.memberSpace(args.spaceId);
      const verdict = typeof args.text === "string" ? screen(space, args.text) : { blocked: [], held: [], blockedReasons: [], heldReasons: [] };
      if (verdict.blocked.length > 0) refuse("scoped_word_filter_blocked");
      const edited = await messages.scoped_edit_message(args);
      const channel = context.channel(space, args.channelId);
      const message = channel.messages.find((candidate) => candidate.createOperationId === args.createOperationId);
      if (message !== undefined) {
        if (verdict.held.length > 0) holdMessage(space, message, verdict.held);
        else message.review = null;
      }
      return edited;
    },
  };
}
