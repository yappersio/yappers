#!/usr/bin/env node
// /roll 2d6 rolls dice. With no argument it rolls one six-sided die.

import { createBot } from "../../sdk-js/yappers-bot.mjs";

const bot = createBot();

function parseRoll(args) {
  const text = args.trim();
  if (!text) return { count: 1, sides: 6 };

  const match = /^(\d*)d(\d+)$/i.exec(text);
  if (!match) return null;

  const count = match[1] ? Number(match[1]) : 1;
  const sides = Number(match[2]);
  if (count < 1 || count > 20 || sides < 2 || sides > 1000) return null;
  return { count, sides };
}

bot.on("hello", async () => {
  await bot.registerCommands([
    { name: "roll", description: "Roll dice, for example /roll 2d6" },
  ]);
});

bot.on("command", async (event) => {
  if (event.name !== "roll") return;

  const formula = parseRoll(event.args);
  if (!formula) {
    await bot.reply(
      event,
      "Usage: /roll 2d6 (1-20 dice, 2-1000 sides each)"
    );
    return;
  }

  const rolls = [];
  for (let index = 0; index < formula.count; index += 1) {
    rolls.push(Math.floor(Math.random() * formula.sides) + 1);
  }

  const total = rolls.reduce((sum, roll) => sum + roll, 0);
  const detail =
    rolls.length === 1 ? `${rolls[0]}` : `${rolls.join(" + ")} = ${total}`;
  await bot.reply(
    event,
    `🎲 ${formula.count}d${formula.sides}: ${detail}`
  );
});
