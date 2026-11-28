// The fake server in sdk.test.mjs drives this bot.

import { createBot } from "../yappers-bot.mjs";

const bot = createBot();

// A timer that never fires: the bot must still end when the server closes stdin.
setInterval(() => {}, 1 << 30);

bot.on("hello", async (hello) => {
  await bot.setProfile({
    about: `hello:${hello.bot}:${hello.spaces.length}`,
  });
});

bot.on("message", async (event) => {
  const result = await bot.send({
    space: event.space,
    channel: event.channel,
    thread: event.thread ?? undefined,
    text: `saw:${event.message.text}`,
  });
  await bot.setProfile({ about: `sent:${result.message_id}` });
});

bot.yapp("app-1").on("move", async (payload, event) => {
  await bot.setProfile({ about: `yapp:${payload.x}:${event.serial}` });
});

bot.yapp("app-2").on("move", async (payload) => {
  await bot.setProfile({ about: `unsafe:${payload.x}` });
});

bot.on("poll_closed", async (event) => {
  await bot.setProfile({ about: `poll:${event.poll}:${event.results.total_votes}` });
});

bot.on("command", async (event) => {
  if (event.name === "kv") {
    try {
      await bot.kv.set("score:ada", { points: 3 });
      const value = await bot.kv.get("score:ada");
      const page = await bot.kv.list({ prefix: "score:", limit: 10 });
      await bot.kv.delete("score:ada");
      await bot.kv.set("big", "x");
      await bot.setProfile({ about: `kv:${value.points}:${page.keys.join(",")}` });
    } catch (error) {
      await bot.setProfile({ about: `kv-error:${error.code}` });
    }
    return;
  }

  if (event.name === "error") {
    try {
      await bot.send({
        space: event.space,
        channel: event.channel,
        text: "please fail",
      });
    } catch (error) {
      await bot.setProfile({ about: `error:${error.code}` });
    }
    return;
  }

  if (event.name === "oversize") {
    try {
      await bot.send({
        space: event.space,
        channel: event.channel,
        text: "x".repeat(300 * 1024),
      });
      await bot.setProfile({ about: "oversize:accepted" });
    } catch (error) {
      await bot.setProfile({ about: `oversize:${error.code}` });
    }
    return;
  }

  if (event.name === "yapps") {
    const sent = await bot.sendYapp({
      space: event.space,
      channel: event.channel,
      yapp: "catalog-1",
      title: "Checklist",
    });
    await bot.updateYapp("a".repeat(64), { type: "move", x: 1 });
    const poll = await bot.sendPoll({
      space: event.space,
      channel: event.channel,
      question: "Lunch?",
      options: ["Pizza", "Salad"],
      duration_s: 60,
      multi: true,
    });
    const filter = await bot.subscribe({
      channels: ["c".repeat(64)],
      events: ["message_created"],
    });
    await bot.setProfile({
      about: `yapps:${sent.instance}:${poll.poll}:${filter.events}`,
    });
  }
});
