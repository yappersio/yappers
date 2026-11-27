#!/usr/bin/env node
// Greets each member who joins, in the first channel this bot sees in a Space.

import { createBot } from "../../sdk-js/yappers-bot.mjs";

const bot = createBot();
const firstChannel = new Map();

function rememberChannel(event) {
  if (event.space && event.channel && !firstChannel.has(event.space)) {
    firstChannel.set(event.space, event.channel);
  }
}

for (const eventName of [
  "message",
  "message_edited",
  "reaction_added",
  "thread_created",
]) {
  bot.on(eventName, rememberChannel);
}

bot.on("member_joined", async (event) => {
  const channel = firstChannel.get(event.space) || event.channel;
  if (!channel) {
    console.error(`welcome: no channel seen yet for space ${event.space}`);
    return;
  }

  const name = event.name || "there";
  await bot.send({
    space: event.space,
    channel,
    text: `Welcome, ${name}! 👋`,
  });
});
