#!/usr/bin/env python3
"""/poll question | a | b posts a message and reacts with one number per option."""

import asyncio
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "sdk-py"))

from yappers_bot import create_bot

bot = create_bot()
numbers = ["1️⃣", "2️⃣", "3️⃣", "4️⃣", "5️⃣", "6️⃣", "7️⃣", "8️⃣", "9️⃣", "🔟"]
usage = "Usage: /poll question | option one | option two"


async def on_hello(_hello):
    await bot.register_commands(
        [{"name": "poll", "description": "Make a quick reaction poll"}]
    )


async def on_command(event):
    if event["name"] != "poll":
        return

    parts = [part.strip() for part in event["args"].split("|")]
    question = parts.pop(0) if parts else ""
    options = [part for part in parts if part]

    if not question or len(options) < 2 or len(options) > len(numbers):
        await bot.reply(event, usage)
        return

    text = "\n".join(
        [f"📊 {question}"]
        + [
            f"{numbers[index]} {option}"
            for index, option in enumerate(options)
        ]
    )

    result = await bot.send(
        space=event["space"],
        channel=event["channel"],
        thread=event.get("thread"),
        text=text,
    )

    await asyncio.gather(
        *[
            bot.react(
                space=event["space"],
                channel=event["channel"],
                message_id=result["message_id"],
                emoji=numbers[index],
            )
            for index in range(len(options))
        ]
    )


bot.on("hello", on_hello)
bot.on("command", on_command)


async def main():
    await bot.run()


if __name__ == "__main__":
    asyncio.run(main())
