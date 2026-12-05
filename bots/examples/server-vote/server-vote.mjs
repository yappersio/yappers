#!/usr/bin/env node
// /vote — post the poll Yapp (or a native poll), tally secret ballots, close and report.
//
// A ballot is a private `webxdc.host.call("vote", {option})`: the page never
// publishes a choice, and the bot publishes only counts. Raw voter accounts
// stay in per-member kv keys; no account id reaches a public update.

import { createBot } from "../../sdk-js/yappers-bot.mjs";

const CLOSE_MS = Math.max(1_000, Number(process.env.VOTE_CLOSE_MS ?? 60_000));
const PUBLISH_EVERY_MS = Math.max(1, Number(process.env.VOTE_BATCH_MS ?? 10_000));
const DEFAULT_QUESTION = "Your question";
const MAX_OPTIONS = 10;

const bot = createBot();
const polls = new Map();
const locks = new Map();
const publishTimers = new Map();

const command = {
  name: "vote",
  description: "Run a server-wide vote",
  options: [
    {
      name: "question",
      description: "The question, then | separated options",
      type: "string",
      required: true,
    },
    {
      name: "duration_s",
      description: "How long the vote runs, in seconds",
      type: "integer",
    },
    {
      name: "native",
      description: "Use a native poll instead of the Yapp",
      type: "boolean",
    },
  ],
};

bot.on("hello", async () => {
  await bot.registerCommands([command]);
  await resume();
});

// Every result card's button: only the caller sees the detail.
bot.onComponent("vote:", async (interaction) => {
  const poll = polls.get(interaction.customId.slice("vote:details:".length));
  if (!poll) {
    await interaction.error("unknown_method");
    return;
  }
  if (poll.native) {
    await interaction.reply({
      ephemeral: "This is a native poll; its counts are on the poll card.",
    });
    return;
  }
  const lines = poll.options.map(
    (option) => `${option.text}: ${poll.counts[option.id] ?? 0}`
  );
  await interaction.reply({
    ephemeral: {
      text: `${poll.question}\n${lines.join("\n")}\nTotal: ${poll.total}`,
    },
  });
});

bot.on("command", async (event) => {
  if (event.name !== "vote") return;
  const parsed = parse(event);
  if (!parsed) {
    await bot.reply(event, "Usage: /vote question | option | option");
    return;
  }
  const { question, options, duration, native } = parsed;
  try {
    if (native) {
      const sent = await bot.sendPoll({
        space: event.space,
        channel: event.channel,
        question,
        options: options.map((option) => option.text),
        duration_s: Math.max(1, Math.round(duration / 1_000)),
        multi: false,
      });
      const record = {
        v: 1,
        id: sent.poll,
        native: true,
        instance: null,
        space: event.space,
        channel: event.channel,
        question,
        options,
        counts: {},
        total: 0,
        closes_at: Date.now() + duration,
        finished: false,
        result_message_id: null,
        last_publish_ms: 0,
      };
      polls.set(sent.poll, record);
      await save(record);
      setTimeout(() => finish(sent.poll), duration);
      await bot.reply(event, "The native poll is open. Vote on its card.");
      return;
    }

    const sent = await bot.sendYapp({
      space: event.space,
      channel: event.channel,
      yapp: "package:poll.xdc",
      title: "Poll",
    });
    const record = {
      v: 1,
      id: sent.instance,
      native: false,
      instance: sent.instance,
      message_id: sent.message_id ?? null,
      space: event.space,
      channel: event.channel,
      question,
      options,
      counts: Object.fromEntries(options.map((option) => [option.id, 0])),
      total: 0,
      closes_at: Date.now() + duration,
      finished: false,
      result_message_id: null,
      last_publish_ms: 0,
    };
    polls.set(record.id, record);
    await save(record);
    register(record);
    await publish(record);
    setTimeout(() => finish(record.id), duration);
    await bot.reply(event, "The vote is open in the poll card.");
  } catch (error) {
    if (error.code === "rate_limited") return;
    await bot.reply(event, `The vote could not start (${error.code}).`);
  }
});

async function resume() {
  for (const key of await keys("vote:")) {
    if (key.split(":").length !== 2) continue;
    const record = await bot.kv.get(key);
    if (!record || record.v !== 1 || typeof record.id !== "string") continue;
    record.last_publish_ms = 0;
    polls.set(record.id, record);
    if (record.finished) continue;
    if (record.native) {
      // A native poll's card is the host's; only re-arm its close.
    } else {
      register(record);
    }
    const delay = Math.max(0, record.closes_at - Date.now());
    setTimeout(() => finish(record.id), delay);
  }
}

function register(record) {
  bot.yapp(record.instance).handle(
    "vote",
    async (interaction) => {
      const option = interaction.params?.option;
      if (typeof option !== "string" || !record.options.some((entry) => entry.id === option)) {
        await interaction.error("invalid_params");
        return;
      }
      const account = interaction.sender;
      if (typeof account !== "string" || !account) {
        await interaction.error("forbidden");
        return;
      }
      const outcome = await withLock(record.id, async () => {
        // Re-check under the same lock as finish: a vote never lands after it.
        if (record.finished || Date.now() >= record.closes_at) return "closed";
        const previous = await voter(record, account);
        // The voter's own key is the ledger: it is stored first, and the counts change only once
        // it is, so a refused write (rate limit, quota) never leaves a ballot counted twice.
        await bot.kv.set(voterKey(record.id, account), { v: 1, option });
        if (previous && previous !== option) {
          record.counts[previous] = Math.max(0, (record.counts[previous] ?? 0) - 1);
        }
        if (!previous) record.total += 1;
        record.counts[option] = (record.counts[option] ?? 0) + 1;
        await save(record);
        await schedulePublish(record);
        return "ok";
      });
      if (outcome !== "ok") {
        await interaction.error("forbidden");
        return;
      }
      await interaction.result({ option });
    },
    {
      params: {
        type: "object",
        properties: { option: { type: "string" } },
        required: ["option"],
        additionalProperties: false,
      },
    }
  );
}

function withLock(id, work) {
  const previous = locks.get(id) ?? Promise.resolve();
  const next = previous.catch(() => {}).then(work);
  locks.set(id, next);
  next.finally(() => {
    if (locks.get(id) === next) locks.delete(id);
  }).catch(() => {});
  return next;
}

function parse(event) {
  const raw = ((event.args ?? "").trim() || (event.options?.question ?? "").trim());
  const durationMatch = raw.match(/(?:^|\s)duration(?:_s)?[=:]\s*(\d+)\b/);
  const nativeFlag = /\s--native\b/.test(` ${raw}`);
  const cleaned = raw
    .replace(/(?:^|\s)duration(?:_s)?[=:]\s*\d+\b/, "")
    .replace(/\s--native\b/, "")
    .trim();
  const [head, ...rest] = cleaned.split("|").map((part) => part.trim()).filter(Boolean);
  if (!head) return null;
  const labels = rest.length > 0 ? rest : ["Yes", "No"];
  if (labels.length < 2 || labels.length > MAX_OPTIONS) return null;
  const options = labels.map((text, index) => ({
    id: `o${index}`,
    text: text.slice(0, 120),
  }));
  const durationSeconds = Number(durationMatch?.[1] ?? event.options?.duration_s ?? 0);
  const duration =
    Number.isFinite(durationSeconds) && durationSeconds > 0
      ? Math.min(durationSeconds * 1_000, 7 * 24 * 60 * 60 * 1_000)
      : CLOSE_MS;
  return {
    question: head.slice(0, 300) || DEFAULT_QUESTION,
    options,
    duration,
    native: event.options?.native === true || nativeFlag,
  };
}

async function finish(id) {
  const record = polls.get(id);
  if (!record) return;
  // The same per-poll lock as a vote: either the vote is counted first, or it
  // sees `finished` and is refused. The final closed publish is the last word.
  await withLock(id, async () => {
    if (record.finished) return;
    record.finished = true;
    const timer = publishTimers.get(id);
    if (timer) {
      clearTimeout(timer);
      publishTimers.delete(id);
    }
    await save(record);
    if (!record.native) await publish(record, true);
    const lines = record.options.map(
      (option) => `${option.text}: ${record.counts[option.id] ?? 0}`
    );
    const summary = `${record.question}\n${lines.join(" · ")} · ${record.total} total`;
    try {
      const card = await bot.send({
        space: record.space,
        channel: record.channel,
        text: summary,
        embeds: [
          {
            title: record.native ? "Poll closed" : "Vote closed",
            description: summary,
            color: 3,
          },
        ],
        components: [
          {
            buttons: [
              {
                label: "Show details",
                style: "secondary",
                custom_id: `vote:details:${record.id}`,
              },
            ],
          },
        ],
      });
      record.result_message_id = card?.message_id ?? null;
    } catch (error) {
      if (error.code !== "forbidden") console.error(`vote: result card failed: ${error.code}`);
    }
    await save(record);
  });
}

/// Publishes counts at most once per batch while the poll is open; a close
/// publishes immediately and cancels the pending batch.
async function schedulePublish(record) {
  if (record.finished) return;
  const now = Date.now();
  const wait = Math.max(0, (record.last_publish_ms ?? 0) + PUBLISH_EVERY_MS - now);
  if (wait === 0) {
    await publish(record);
    return;
  }
  if (publishTimers.has(record.id)) return;
  const timer = setTimeout(() => {
    publishTimers.delete(record.id);
    withLock(record.id, async () => {
      if (record.finished) return;
      await publish(record);
    }).catch(() => {});
  }, wait);
  publishTimers.set(record.id, timer);
}

async function publish(record, closed = false) {
  record.last_publish_ms = Date.now();
  await bot.updateYapp(record.instance, {
    v: 1,
    type: "poll",
    kind: "poll",
    question: record.question,
    options: record.options.map((option) => ({
      id: option.id,
      text: option.text,
      count: record.counts[option.id] ?? 0,
    })),
    counts: record.counts,
    total: record.total,
    closed,
    ends_at_ms: record.closes_at,
  });
}

async function voter(record, account) {
  const held = await bot.kv.get(voterKey(record.id, account));
  return held && typeof held.option === "string" ? held.option : null;
}

async function save(record) {
  await bot.kv.set(key(record.id), record);
}

async function keys(prefix) {
  const found = [];
  let after;
  for (;;) {
    const page = await bot.kv.list({ prefix, after, limit: 200 });
    found.push(...page.keys);
    if (!page.next) return found;
    after = page.next;
  }
}

function key(id) {
  return `vote:${id}`;
}

function voterKey(id, account) {
  return `vote:${id}:v:${account}`;
}
