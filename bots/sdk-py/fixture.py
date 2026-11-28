"""The fake server in test_sdk.py drives this bot."""

import asyncio
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))

from yappers_bot import create_bot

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


async def on_command(event):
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


bot.on("hello", on_hello)
bot.on("message", on_message)
bot.on("command", on_command)


async def main():
    await bot.run()


if __name__ == "__main__":
    asyncio.run(main())
