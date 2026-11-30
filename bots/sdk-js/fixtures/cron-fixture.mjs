// The fake server in sdk.test.mjs drives this bot: scheduled jobs and lifecycle events.

import { createBot } from "../yappers-bot.mjs";

const bot = createBot({
  crons: [
    {
      name: "count",
      every: "5m",
      run: async (tick) => {
        await bot.setProfile({ about: `count:${tick.missed}` });
      },
    },
    {
      name: "digest",
      cron: "0 9 * * *",
      tz: "+03:00",
      missed: "once",
      run: () => {
        throw new Error("the digest broke");
      },
    },
  ],
});

// A timer that never fires: a stop must still end the bot.
setInterval(() => {}, 1 << 30);

bot.on("tick", async (tick) => {
  if (tick.name === "orphan") await bot.setProfile({ about: `generic:${tick.name}` });
});

bot.on("ready", async (event) => {
  await bot.setProfile({ about: `ready:${event.spaces.length}:${event.online}` });
});

bot.on("space_joined", async (event) => {
  await bot.setProfile({ about: `joined:${event.space}` });
});

bot.on("space_left", async (event) => {
  await bot.setProfile({ about: `left:${event.space}:${event.reason}` });
});

bot.on("stop", async () => {
  await bot.setProfile({ about: "bye" });
});

bot.on("command", async (event) => {
  if (event.name === "remind") {
    const result = await bot.cron("reminder:1", "1d", async () => {});
    await bot.setProfile({ about: `cron:${result.next_ms}` });
  }
  if (event.name === "cronlist") {
    const list = await bot.crons();
    await bot.setProfile({ about: `jobs:${list.jobs.length}` });
  }
  if (event.name === "unremind") {
    const result = await bot.removeCron("reminder:1");
    await bot.setProfile({ about: `removed:${result.removed}` });
  }
});
