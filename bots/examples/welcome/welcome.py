#!/usr/bin/env python3
"""Greets each member who joins, in the first channel this bot sees in a Space."""

import asyncio
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "sdk-py"))

from yappers_bot import create_bot

bot = create_bot()
first_channel = {}


def remember_channel(event):
    space = event.get("space")
    channel = event.get("channel")
    if space and channel and space not in first_channel:
        first_channel[space] = channel


async def on_member_joined(event):
    channel = first_channel.get(event["space"]) or event.get("channel")
    if not channel:
        print(
            f"welcome: no channel seen yet for space {event['space']}",
            file=sys.stderr,
        )
        return

    name = event.get("name") or "there"
    await bot.send(
        space=event["space"],
        channel=channel,
        text=f"Welcome, {name}! 👋",
    )


for event_name in (
    "message",
    "message_edited",
    "reaction_added",
    "thread_created",
):
    bot.on(event_name, remember_channel)

bot.on("member_joined", on_member_joined)


async def main():
    await bot.run()


if __name__ == "__main__":
    asyncio.run(main())
