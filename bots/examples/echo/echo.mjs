#!/usr/bin/env node
// /echo <text> repeats the text back to the same channel.

import { createBot } from "../../sdk-js/yappers-bot.mjs";

const bot = createBot();

bot.on("hello", async () => {
  await bot.registerCommands([
    { name: "echo", description: "Repeat the text you give it" },
  ]);
});

bot.on("command", async (event) => {
  if (event.name !== "echo") return;

  const text = event.args.trim();
  await bot.reply(event, text || "Usage: /echo <text>");
});
