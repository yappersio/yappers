"""The fake server in test_sdk.py drives this bot: scheduled jobs and lifecycle events."""

import asyncio
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))

from yappers_bot import create_bot


async def count(tick):
    await bot.set_profile(about=f"count:{tick['missed']}")


def digest(_tick):
    raise RuntimeError("the digest broke")


bot = create_bot(
    crons=[
        {"name": "count", "every": "5m", "run": count},
        {
            "name": "digest",
            "cron": "0 9 * * *",
            "tz": "+03:00",
            "missed": "once",
            "run": digest,
        },
    ]
)


async def on_tick(tick):
    if tick["name"] == "orphan":
        await bot.set_profile(about=f"generic:{tick['name']}")


async def on_ready(event):
    await bot.set_profile(about=f"ready:{len(event['spaces'])}:{event['online']}")


async def on_joined(event):
    await bot.set_profile(about=f"joined:{event['space']}")


async def on_left(event):
    await bot.set_profile(about=f"left:{event['space']}:{event['reason']}")


async def on_stop(_event):
    await bot.set_profile(about="bye")


async def nothing(_tick):
    return None


async def on_command(event):
    if event["name"] == "remind":
        result = await bot.cron("reminder:1", "1d", nothing)
        await bot.set_profile(about=f"cron:{result['next_ms']}")
    if event["name"] == "cronlist":
        listing = await bot.crons()
        await bot.set_profile(about=f"jobs:{len(listing['jobs'])}")
    if event["name"] == "unremind":
        result = await bot.remove_cron("reminder:1")
        await bot.set_profile(about=f"removed:{str(result['removed']).lower()}")


bot.on("tick", on_tick)
bot.on("ready", on_ready)
bot.on("space_joined", on_joined)
bot.on("space_left", on_left)
bot.on("stop", on_stop)
bot.on("command", on_command)


def _never_ends():
    import threading
    import time

    # A non-daemon thread that never ends: a stop must still end the bot.
    threading.Thread(target=lambda: time.sleep(1 << 30), daemon=False).start()


_never_ends()


async def main():
    await bot.run()


if __name__ == "__main__":
    asyncio.run(main())
