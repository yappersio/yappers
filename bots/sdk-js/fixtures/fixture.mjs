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
  if (event.name === "rich") {
    const sent = await bot.send({
      space: event.space,
      channel: event.channel,
      text: "cards",
      embeds: [
        {
          title: "Poll",
          description: "Pick one",
          color: 3,
          fields: [{ name: "A", value: "1", inline: true }],
        },
      ],
      components: [
        {
          buttons: [
            { label: "Yes", custom_id: "vote:yes", style: "success" },
            { label: "Docs", style: "link", url: "https://example.com" },
          ],
        },
        {
          select: {
            custom_id: "vote:menu",
            placeholder: "Pick",
            options: [
              { label: "One", value: "1" },
              { label: "Two", value: "2", description: "the second" },
            ],
            min: 1,
            max: 1,
          },
        },
      ],
    });
    await sent.edit({
      text: "edited",
      embeds: [{ description: "new card" }],
      components: [{ buttons: [{ label: "Stop", custom_id: "vote:stop", style: "danger" }] }],
    });
    await bot.setProfile({ about: `rich:${sent.message_id}` });
    return;
  }

  if (event.name === "component") {
    bot.onComponent("vote:", async (interaction) => {
      if (interaction.customId === "vote:ack") {
        await interaction.ack();
        return;
      }
      if (interaction.customId === "vote:quit") {
        await interaction.error("forbidden");
        return;
      }
      await interaction.reply({
        ephemeral: `yes:${interaction.values?.[0] ?? ""}`,
      });
    });
    bot.onComponent("boom:", () => {
      throw new Error("handler broke");
    });
    await bot.setProfile({ about: "component:registered" });
    return;
  }

  if (event.name === "method") {
    bot.yapp("a".repeat(32)).handle(
      "draw",
      async (interaction) => {
        if (!bot.dedupe(interaction.callId)) {
          await interaction.error("rate_limited");
          return;
        }
        await interaction.result({ points: interaction.params.n * 2 });
      },
      {
        roles: ["c".repeat(64)],
        params: {
          type: "object",
          properties: { n: { type: "integer" } },
          required: ["n"],
          additionalProperties: false,
        },
        cooldownMs: 1000,
      }
    );
    await bot.setProfile({ about: "method:registered" });
    return;
  }

  if (event.name === "status") {
    const status = await bot.status();
    await bot.setProfile({
      about: `status:${status.interactions.received}`,
    });
    return;
  }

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
