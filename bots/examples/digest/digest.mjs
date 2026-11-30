#!/usr/bin/env node
// Scheduled jobs and lifecycle events: every 5 minutes the bot logs each Space's member
// count, and every morning at 09:00 it posts a digest of yesterday into the channel a member
// picked with `/digest here`. The host keeps the schedules; the bot keeps only its counts.

import { createBot } from "../../sdk-js/yappers-bot.mjs";

// The digest's time zone: a fixed offset such as +03:00 (UTC by default).
const TZ = process.env.DIGEST_TZ || "UTC";
const MEMBERS_PAGE = 500;

// Per Space: messages and joins seen since the last digest. Kept in the bot's kv store on
// every 5 minute tick and on stop, so a restart loses at most a few minutes of counting.
let counts = {};

const bot = createBot({
  crons: [
    { name: "member-count", every: "5m", run: logMemberCounts },
    // A digest missed while the bot was down is still posted once when it comes back.
    { name: "daily-digest", cron: "0 9 * * *", tz: TZ, missed: "once", run: postDigests },
  ],
});

function count(space) {
  counts[space] ??= { messages: 0, joins: 0 };
  return counts[space];
}

async function saveCounts() {
  await bot.kv.set("digest:counts", counts);
}

async function memberCount(space) {
  let total = 0;
  let after;
  do {
    const page = await bot.listMembers({ space, after, limit: MEMBERS_PAGE });
    total += page.members.length;
    after = page.next ?? undefined;
  } while (after);
  return total;
}

async function logMemberCounts() {
  for (const space of bot.spaces) {
    console.error(`digest: ${space.name ?? space.id} has ${await memberCount(space.id)} members`);
  }
  await saveCounts();
}

async function postDigests(tick) {
  const late = tick.missed > 0 ? " (late: the bot was away)" : "";
  for (const space of bot.spaces) {
    const channel = await bot.kv.get(`digest:channel:${space.id}`);
    if (!channel) continue;
    const { messages, joins } = count(space.id);
    await bot.send({
      space: space.id,
      channel,
      text: `Daily digest${late}: ${messages} messages and ${joins} new members since the last one.`,
    });
    counts[space.id] = { messages: 0, joins: 0 };
  }
  await saveCounts();
}

bot.on("hello", async () => {
  counts = (await bot.kv.get("digest:counts")) ?? {};
  await bot.registerCommands([
    { name: "digest", description: "Post the daily digest in this channel: /digest here" },
  ]);
});

bot.on("ready", (event) => {
  console.error(`digest: ready in ${event.spaces.length} Spaces (online: ${event.online})`);
});

bot.on("space_joined", (event) => {
  console.error(`digest: joined ${event.name ?? event.space}`);
  // Keep `bot.spaces` current for the jobs.
  if (!bot.spaces.some((space) => space.id === event.space)) {
    bot.spaces.push({ id: event.space, name: event.name });
  }
});

bot.on("space_left", async (event) => {
  console.error(`digest: left ${event.name ?? event.space} (${event.reason})`);
  bot.spaces.splice(0, bot.spaces.length, ...bot.spaces.filter((s) => s.id !== event.space));
  delete counts[event.space];
  await bot.kv.delete(`digest:channel:${event.space}`);
});

bot.on("message", (event) => {
  count(event.space).messages += 1;
});

bot.on("member_joined", (event) => {
  count(event.space).joins += 1;
});

bot.on("command", async (event) => {
  if (event.name !== "digest") return;
  if (event.args.trim() !== "here") {
    await bot.reply(event, "Usage: /digest here");
    return;
  }
  await bot.kv.set(`digest:channel:${event.space}`, event.channel);
  await bot.reply(event, "The daily digest will be posted here.");
});

bot.on("stop", saveCounts);
