"""The fake server in test_sdk.py drives this bot."""

import asyncio
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))

from yappers_bot import (
    Button,
    ComponentRow,
    Embed,
    EmbedField,
    Select,
    SelectOption,
    create_bot,
)

bot = create_bot()


def _never_ends():
    import threading
    import time

    # A non-daemon thread that never ends: the bot must still exit when stdin closes.
    threading.Thread(target=lambda: time.sleep(1 << 30), daemon=False).start()


_never_ends()


async def on_hello(hello):
    await bot.set_profile(
        about=f"hello:{hello['bot']}:{len(hello['spaces'])}"
    )


async def on_message(event):
    result = await bot.send(
        space=event["space"],
        channel=event["channel"],
        thread=event.get("thread"),
        text=f"saw:{event['message']['text']}",
    )
    await bot.set_profile(about=f"sent:{result['message_id']}")


async def on_yapp_move(payload, event):
    await bot.set_profile(about=f"yapp:{payload['x']}:{event['serial']}")


async def on_unsafe_move(payload, _event):
    await bot.set_profile(about=f"unsafe:{payload['x']}")


async def on_poll_closed(event):
    await bot.set_profile(
        about=f"poll:{event['poll']}:{event['results']['total_votes']}"
    )


bot.yapp("app-1").on("move", on_yapp_move)
bot.yapp("app-2").on("move", on_unsafe_move)
bot.on("poll_closed", on_poll_closed)


async def on_command(event):
    if event["name"] == "rich":
        sent = await bot.send(
            space=event["space"],
            channel=event["channel"],
            text="cards",
            embeds=[
                Embed(
                    title="Poll",
                    description="Pick one",
                    color=3,
                    fields=[EmbedField(name="A", value="1", inline=True)],
                )
            ],
            components=[
                ComponentRow(
                    buttons=[
                        Button(label="Yes", custom_id="vote:yes", style="success"),
                        Button(
                            label="Docs", style="link", url="https://example.com"
                        ),
                    ]
                ),
                ComponentRow(
                    select=Select(
                        custom_id="vote:menu",
                        placeholder="Pick",
                        options=[
                            SelectOption(label="One", value="1"),
                            SelectOption(
                                label="Two", value="2", description="the second"
                            ),
                        ],
                        min=1,
                        max=1,
                    )
                ),
            ],
        )
        await sent.edit(
            text="edited",
            embeds=[Embed(description="new card")],
            components=[
                ComponentRow(
                    buttons=[
                        Button(label="Stop", custom_id="vote:stop", style="danger")
                    ]
                )
            ],
        )
        await bot.set_profile(about=f"rich:{sent['message_id']}")
        return

    if event["name"] == "component":
        async def on_vote(interaction):
            if interaction.custom_id == "vote:ack":
                await interaction.ack()
                return
            if interaction.custom_id == "vote:quit":
                await interaction.error("forbidden")
                return
            values = interaction.values or [""]
            await interaction.reply(ephemeral=f"yes:{values[0]}")

        async def on_boom(_interaction):
            raise RuntimeError("handler broke")

        bot.on_component("vote:", on_vote)
        bot.on_component("boom:", on_boom)
        await bot.set_profile(about="component:registered")
        return

    if event["name"] == "method":
        async def on_draw(interaction):
            if not bot.dedupe(interaction.callId):
                await interaction.error("rate_limited")
                return
            await interaction.result({"points": interaction.params["n"] * 2})

        bot.yapp("a" * 32).handle(
            "draw",
            on_draw,
            roles=["c" * 64],
            params={
                "type": "object",
                "properties": {"n": {"type": "integer"}},
                "required": ["n"],
                "additionalProperties": False,
            },
            cooldown_ms=1000,
        )
        await bot.set_profile(about="method:registered")
        return

    if event["name"] == "status":
        status = await bot.status()
        await bot.set_profile(
            about=f"status:{status['interactions']['received']}"
        )
        return

    if event["name"] == "kv":
        try:
            await bot.kv.set("score:ada", {"points": 3})
            value = await bot.kv.get("score:ada")
            page = await bot.kv.list(prefix="score:", limit=10)
            await bot.kv.delete("score:ada")
            await bot.kv.set("big", "x")
            keys = ",".join(page["keys"])
            await bot.set_profile(about=f"kv:{value['points']}:{keys}")
        except Exception as error:
            await bot.set_profile(about=f"kv-error:{error.code}")
        return

    if event["name"] == "error":
        try:
            await bot.send(
                space=event["space"],
                channel=event["channel"],
                text="please fail",
            )
        except Exception as error:
            await bot.set_profile(about=f"error:{error.code}")
        return

    if event["name"] == "oversize":
        try:
            await bot.send(
                space=event["space"],
                channel=event["channel"],
                text="x" * (300 * 1024),
            )
            await bot.set_profile(about="oversize:accepted")
        except Exception as error:
            await bot.set_profile(about=f"oversize:{error.code}")
        return

    if event["name"] == "yapps":
        sent = await bot.send_yapp(
            space=event["space"],
            channel=event["channel"],
            yapp="catalog-1",
            title="Checklist",
        )
        await bot.update_yapp("a" * 64, {"type": "move", "x": 1})
        poll = await bot.send_poll(
            space=event["space"],
            channel=event["channel"],
            question="Lunch?",
            options=["Pizza", "Salad"],
            duration_s=60,
            multi=True,
        )
        filter_result = await bot.subscribe(
            channels=["c" * 64], events=["message_created"]
        )
        await bot.set_profile(
            about=f"yapps:{sent['instance']}:{poll['poll']}:{filter_result['events']}"
        )


bot.on("hello", on_hello)
bot.on("message", on_message)
bot.on("command", on_command)


async def main():
    await bot.run()


if __name__ == "__main__":
    asyncio.run(main())
