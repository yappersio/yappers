#!/usr/bin/env python3
"""/echo <text> repeats the text back to the same channel."""

import asyncio
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "sdk-py"))

from yappers_bot import create_bot

bot = create_bot()


async def on_hello(_hello):
    await bot.register_commands(
        [{"name": "echo", "description": "Repeat the text you give it"}]
    )


async def on_command(event):
    if event["name"] != "echo":
        return

    text = event["args"].strip()
    await bot.reply(event, text or "Usage: /echo <text>")


bot.on("hello", on_hello)
bot.on("command", on_command)


async def main():
    await bot.run()


if __name__ == "__main__":
    asyncio.run(main())
