#!/usr/bin/env python3
"""/roll 2d6 rolls dice. With no argument it rolls one six-sided die."""

import asyncio
import random
import re
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "sdk-py"))

from yappers_bot import create_bot

bot = create_bot()


def parse_roll(args):
    text = args.strip()
    if not text:
        return 1, 6

    match = re.fullmatch(r"(\d*)d(\d+)", text, re.IGNORECASE)
    if not match:
        return None

    count = int(match.group(1) or "1")
    sides = int(match.group(2))
    if count < 1 or count > 20 or sides < 2 or sides > 1000:
        return None
    return count, sides


async def on_hello(_hello):
    await bot.register_commands(
        [{"name": "roll", "description": "Roll dice, for example /roll 2d6"}]
    )


async def on_command(event):
    if event["name"] != "roll":
        return

    formula = parse_roll(event["args"])
    if formula is None:
        await bot.reply(
            event, "Usage: /roll 2d6 (1-20 dice, 2-1000 sides each)"
        )
        return

    count, sides = formula
    rolls = [random.randint(1, sides) for _ in range(count)]
    detail = str(rolls[0]) if count == 1 else f"{' + '.join(map(str, rolls))} = {sum(rolls)}"
    await bot.reply(event, f"🎲 {count}d{sides}: {detail}")


bot.on("hello", on_hello)
bot.on("command", on_command)


async def main():
    await bot.run()


if __name__ == "__main__":
    asyncio.run(main())
