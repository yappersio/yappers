#!/usr/bin/env node
// /vote — post the poll Yapp (or a native poll), tally votes, close and report.

import { createBot } from "../../sdk-js/yappers-bot.mjs";

const CLOSE_MS = Math.max(1_000, Number(process.env.VOTE_CLOSE_MS ?? 60_000));
const DEFAULT_QUESTION = "Your question";

const bot = createBot();
const polls = new Map();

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
        voters: {},
        closes_at: Date.now() + duration,
      };
      polls.set(sent.poll, record);
      await bot.kv.set(`vote:${sent.poll}`, plain(record));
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
      voters: {},
      closes_at: Date.now() + duration,
    };
    polls.set(record.id, record);
    await bot.kv.set(`vote:${record.id}`, plain(record));
    bot.yapp(record.instance).on("vote", (payload, update) =>
      vote(record, payload, update)
    );
    await publish(record);
    setTimeout(() => finish(record.id), duration);
    await bot.reply(event, "The vote is open in the poll card.");
  } catch (error) {
    if (error.code === "rate_limited") return;
    await bot.reply(event, `The vote could not start (${error.code}).`);
  }
});

function parse(event) {
  const raw = ((event.args ?? "").trim() || (event.options?.question ?? "").trim());
  const durationMatch = raw.match(/(?:^|\s)duration(?:_s)?[=:]\s*(\d+)\b/);
  const nativeFlag = /\s--native\b/.test(` ${raw}`);
  const cleaned = raw.replace(/(?:^|\s)duration(?:_s)?[=:]\s*\d+\b/, "").replace(/\s--native\b/, "").trim();
  const [head, ...rest] = cleaned.split("|").map((part) => part.trim()).filter(Boolean);
  if (!head) return null;
  const labels = rest.length > 0 ? rest : ["Yes", "No"];
  if (labels.length < 2 || labels.length > 10) return null;
  const options = labels.map((text, index) => ({
    id: `o${index}`,
    text: text.slice(0, 120),
  }));
  const durationSeconds = Number(
    durationMatch?.[1] ?? event.options?.duration_s ?? 0
  );
  const duration = Number.isFinite(durationSeconds) && durationSeconds > 0
    ? Math.min(durationSeconds * 1_000, 7 * 24 * 60 * 60 * 1_000)
    : CLOSE_MS;
  return {
    question: head.slice(0, 300) || DEFAULT_QUESTION,
    options,
    duration,
    native: event.options?.native === true || nativeFlag,
  };
}

async function vote(record, payload, update) {
  if (payload?.v !== 1 || (payload.type ?? payload.kind) !== "vote") return;
  const sender = update.sender;
  if (typeof sender !== "string" || !sender) return;
  if (record.voters[sender]) return;
  const option = record.options.find((entry) => entry.id === payload.option);
  if (!option) return;
  record.voters[sender] = option.id;
  record.counts[option.id] = (record.counts[option.id] ?? 0) + 1;
  record.total += 1;
  await bot.kv.set(`vote:${record.id}`, plain(record));
  await publish(record);
}

async function finish(id) {
  const record = polls.get(id);
  if (!record || record.finished) return;
  record.finished = true;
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
  await bot.kv.set(`vote:${record.id}`, plain(record));
}

async function publish(record, closed = false) {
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

function plain(record) {
  return { ...record, voters: { ...record.voters } };
}
