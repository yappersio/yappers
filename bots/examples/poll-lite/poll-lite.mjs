#!/usr/bin/env node
// /poll question | a | b posts a message and reacts with one number per option.

import { createBot } from "../../sdk-js/yappers-bot.mjs";

const bot = createBot();
const numbers = ["1️⃣", "2️⃣", "3️⃣", "4️⃣", "5️⃣", "6️⃣", "7️⃣", "8️⃣", "9️⃣", "🔟"];
const usage = "Usage: /poll question | option one | option two";

bot.on("hello", async () => {
  await bot.registerCommands([
    { name: "poll", description: "Make a quick reaction poll" },
  ]);
});

bot.on("command", async (event) => {
  if (event.name !== "poll") return;

  const parts = event.args.split("|").map((part) => part.trim());
  const question = parts.shift() || "";
  const options = parts.filter(Boolean);

  if (!question || options.length < 2 || options.length > numbers.length) {
    await bot.reply(event, usage);
    return;
  }

  const text = [
    `📊 ${question}`,
    ...options.map((option, index) => `${numbers[index]} ${option}`),
  ].join("\n");

  const { message_id: messageId } = await bot.send({
    space: event.space,
    channel: event.channel,
    thread: event.thread ?? undefined,
    text,
  });

  await Promise.all(
    options.map((_option, index) =>
      bot.react({
        space: event.space,
        channel: event.channel,
        messageId,
        emoji: numbers[index],
      })
    )
  );
});
