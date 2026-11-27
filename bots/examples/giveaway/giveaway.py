#!/usr/bin/env python3
"""/giveaway start|end|reroll|list — timed reaction giveaways with durable kv state."""

from __future__ import annotations

import asyncio
import json
import os
import secrets
import shlex
import sys
import time
from pathlib import Path
from typing import Any

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "sdk-py"))

from yappers_bot import BotError, create_bot

EMOJI = "🎉"
INDEX_KEY = "giveaway:index"
PAGE_SIZE = 200
MAX_ITEMS = 200
MAX_WINNERS = 20
MAX_PRIZE = 200
MIN_DURATION_MS = 1_000
MAX_DURATION_MS = 30 * 24 * 60 * 60 * 1_000
SOFT_LIMIT_BYTES = 900 * 1_024
NEW_GIVEAWAY_BYTES = 2_048
RETRY_BASE_MS = max(0, int(float(os.environ.get("GIVEAWAY_RETRY_MS", "250"))))

USAGE = (
    "Usage: /giveaway start prize:<text> duration:<10m|2h|1d> winners:<1-20>, "
    "/giveaway end id:<id>, /giveaway reroll id:<id>, or /giveaway list"
)

COMMAND = {
    "name": "giveaway",
    "description": "Run a reaction giveaway",
    "options": [
        {
            "name": "action",
            "description": "start, end, reroll or list",
            "type": "string",
            "required": True,
            "choices": [
                {"name": value, "value": value}
                for value in ("start", "end", "reroll", "list")
            ],
        },
        {"name": "prize", "description": "Prize to give away", "type": "string"},
        {
            "name": "duration",
            "description": "How long it runs, such as 10m, 2h or 1d",
            "type": "string",
        },
        {
            "name": "winners",
            "description": "How many winners, 1 to 20",
            "type": "integer",
        },
        {"name": "id", "description": "Giveaway id", "type": "string"},
    ],
}

bot = create_bot()
giveaways: dict[str, "LiveGiveaway"] = {}
by_message: dict[str, str] = {}
locks: dict[str, asyncio.Lock] = {}
index_lock = asyncio.Lock()
ready = asyncio.Event()
random_source = secrets.SystemRandom()


class LiveGiveaway:
    def __init__(self, state: dict[str, Any], pages: list[list[str]]) -> None:
        self.state = state
        self.pages = pages
        self.entrants: set[str] = {
            account
            for page in pages
            for account in page
            if account and account != bot.account
        }
        self.timer: asyncio.TimerHandle | None = None


async def request(type_name: str, fields: dict[str, Any] | None = None) -> Any:
    delay = RETRY_BASE_MS
    for attempt in range(4):
        try:
            # The v1 SDK does not wrap kv_* or ephemeral replies yet; the wire
            # methods are still the documented protocol requests.
            return await bot._request(type_name, fields or {})
        except BotError as error:
            if error.code != "rate_limited" or attempt == 3:
                raise
            print(
                f"giveaway: rate limited on {type_name}, retrying in {delay}ms",
                file=sys.stderr,
            )
            await asyncio.sleep(delay / 1_000)
            delay = max(delay * 2, 1)
    raise AssertionError("unreachable")


async def kv_get(key: str) -> Any:
    result = await request("kv_get", {"key": key})
    return (result or {}).get("value")


async def kv_set(key: str, value: Any) -> Any:
    return await request("kv_set", {"key": key, "value": value})


async def kv_delete(key: str) -> None:
    try:
        await request("kv_delete", {"key": key})
    except BotError:
        pass


def state_key(giveaway_id: str) -> str:
    return f"giveaway:{giveaway_id}"


def page_key(giveaway_id: str, page: int) -> str:
    return f"giveaway:{giveaway_id}:entrants:{page}"


def empty_index() -> dict[str, Any]:
    return {"v": 1, "items": [], "total_bytes": 0}


def normalise_index(value: Any) -> dict[str, Any]:
    if not isinstance(value, dict) or not isinstance(value.get("items"), list):
        return empty_index()
    items = [
        item
        for item in value["items"]
        if isinstance(item, dict) and isinstance(item.get("id"), str) and item["id"]
    ]
    return {
        "v": 1,
        "items": items,
        "total_bytes": sum(
            item.get("bytes", 0)
            for item in items
            if isinstance(item.get("bytes"), (int, float))
        ),
    }


async def load_index() -> dict[str, Any]:
    return normalise_index(await kv_get(INDEX_KEY))


def json_bytes(value: Any) -> int:
    return len(json.dumps(value, ensure_ascii=False, separators=(",", ":")).encode("utf-8"))


def estimate_bytes(giveaway: LiveGiveaway) -> int:
    state = json_bytes(giveaway.state)
    pages = sum(json_bytes(page) + 40 for page in giveaway.pages)
    return state + pages


def upsert_index(index: dict[str, Any], giveaway: LiveGiveaway) -> None:
    state = giveaway.state
    item = {
        "id": state["id"],
        "space": state["space"],
        "status": state["status"],
        "entries": len(giveaway.entrants),
        "pages": len(giveaway.pages),
        "bytes": estimate_bytes(giveaway),
        "ended_at_ms": state.get("ended_at_ms"),
    }
    index["items"] = [entry for entry in index["items"] if entry.get("id") != state["id"]]
    index["items"].append(item)
    index["total_bytes"] = sum(
        entry.get("bytes", 0)
        for entry in index["items"]
        if isinstance(entry.get("bytes"), (int, float))
    )


async def save_index(index: dict[str, Any]) -> None:
    index["total_bytes"] = sum(
        entry.get("bytes", 0)
        for entry in index["items"]
        if isinstance(entry.get("bytes"), (int, float))
    )
    await kv_set(INDEX_KEY, index)


async def save_giveaway(giveaway: LiveGiveaway) -> None:
    async with index_lock:
        giveaway.state["entrant_count"] = len(giveaway.entrants)
        giveaway.state["entrant_pages"] = len(giveaway.pages)
        index = await load_index()
        upsert_index(index, giveaway)
        await kv_set(state_key(giveaway.state["id"]), giveaway.state)
        await save_index(index)


async def load_live(giveaway_id: str) -> LiveGiveaway | None:
    if giveaway_id in giveaways:
        return giveaways[giveaway_id]

    state = await kv_get(state_key(giveaway_id))
    if not isinstance(state, dict) or state.get("v") != 1 or state.get("id") != giveaway_id:
        return None

    pages: list[list[str]] = []
    for page in range(int(state.get("entrant_pages") or 0)):
        value = await kv_get(page_key(giveaway_id, page))
        pages.append(
            [entry for entry in value if isinstance(entry, str)]
            if isinstance(value, list)
            else []
        )

    giveaway = LiveGiveaway(state, pages)
    state["entrant_count"] = len(giveaway.entrants)
    giveaways[giveaway_id] = giveaway
    if state.get("message_id"):
        by_message[state["message_id"]] = giveaway_id
    return giveaway


def lock_for(giveaway_id: str) -> asyncio.Lock:
    lock = locks.get(giveaway_id)
    if lock is None:
        lock = asyncio.Lock()
        locks[giveaway_id] = lock
    return lock


async def with_lock(giveaway_id: str, work: Any) -> Any:
    async with lock_for(giveaway_id):
        return await work()


def random_id() -> str:
    return secrets.token_hex(4)[:8]


def parse_duration(value: Any) -> int | None:
    text = str(value or "").strip().lower()
    if len(text) < 2 or text[-1] not in "smhd" or not text[:-1].isdigit():
        return None
    amount = int(text[:-1])
    unit = {"s": 1_000, "m": 60_000, "h": 3_600_000, "d": 86_400_000}[text[-1]]
    milliseconds = amount * unit
    if milliseconds < MIN_DURATION_MS or milliseconds > MAX_DURATION_MS:
        return None
    return milliseconds


def parse_winner_count(value: Any) -> int | None:
    if value is None or value == "":
        return None
    try:
        count = int(value)
    except (TypeError, ValueError):
        return None
    if isinstance(value, float) and not value.is_integer():
        return None
    if str(value).strip() not in {str(count), f"{count}.0"}:
        return None
    if count < 1 or count > MAX_WINNERS:
        return None
    return count


def format_duration(milliseconds: int) -> str:
    left = max(0, milliseconds)
    parts: list[str] = []
    for size, suffix in (
        (86_400_000, "d"),
        (3_600_000, "h"),
        (60_000, "m"),
        (1_000, "s"),
    ):
        count = left // size
        if count:
            parts.append(f"{count}{suffix}")
            left -= count * size
        if len(parts) == 2:
            break
    return " ".join(parts) or "0s"


def strip_quotes(value: Any) -> str:
    text = str(value or "").strip()
    if len(text) >= 2 and text.startswith('"') and text.endswith('"'):
        return text[1:-1]
    return text


def parse_pairs(text: Any) -> dict[str, str]:
    pairs: dict[str, str] = {}
    try:
        tokens = shlex.split(str(text or ""))
    except ValueError:
        tokens = str(text or "").split()
    for token in tokens:
        if ":" in token:
            key, value = token.split(":", 1)
            pairs[key.lower()] = strip_quotes(value)
        elif "prize" not in pairs:
            pairs["prize"] = strip_quotes(token)
    return pairs


def command_input(event: dict[str, Any]) -> dict[str, Any]:
    given = event.get("options")
    if not isinstance(given, dict):
        given = {}
    args = str(event.get("args") or "").strip()
    action = str(given.get("action") or "").strip().lower()

    if not action and args:
        first = args.split(None, 1)[0]
        action = first.lower()
        args = args[len(first) :].strip()

    pairs = parse_pairs(args)
    return {
        "action": action,
        "prize": given.get("prize", pairs.get("prize")),
        "duration": given.get("duration", pairs.get("duration")),
        "winners": given.get("winners", pairs.get("winners")),
        "id": given.get("id", pairs.get("id")),
    }


def invoker_account(event: dict[str, Any]) -> str | None:
    invoker = event.get("invoker")
    if isinstance(invoker, str):
        return invoker
    if isinstance(invoker, dict):
        return invoker.get("account") or invoker.get("id")
    message = event.get("message")
    if isinstance(message, dict):
        author = message.get("author")
        if isinstance(author, dict):
            return author.get("account")
    return None


# Protocol v1 command events do not publish Space roles yet. Until they do,
# management is restricted to the member who started the giveaway.
def can_manage(event: dict[str, Any], giveaway: LiveGiveaway) -> bool:
    creator = giveaway.state.get("creator")
    return bool(creator) and invoker_account(event) == creator


async def ephemeral_reply(event: dict[str, Any], text: str) -> Any:
    fields: dict[str, Any] = {
        "space": event["space"],
        "channel": event["channel"],
        "text": text,
        "ephemeral": True,
    }
    reply_to = (event.get("message") or {}).get("id")
    if reply_to:
        fields["reply_to"] = reply_to
    try:
        return await request("send_message", fields)
    except BotError as error:
        if error.code in {"invalid", "forbidden"}:
            return await bot.reply(event, text)
        raise


async def send_message(
    event: dict[str, Any], text: str, **extra: Any
) -> dict[str, Any]:
    fields: dict[str, Any] = {
        "space": event["space"],
        "channel": event["channel"],
        "text": text,
    }
    if event.get("thread") is not None:
        fields["thread"] = event["thread"]
    fields.update(extra)
    return await request("send_message", fields)


def announcement_text(state: dict[str, Any]) -> str:
    winners = state["winners"]
    return "\n".join(
        [
            f"🎉 Giveaway: {state['prize']}",
            f"React with {EMOJI} to enter.",
            f"Ends in {format_duration(state['duration_ms'])} · {winners} winner"
            f"{'' if winners == 1 else 's'}",
            f"ID: {state['id']}",
        ]
    )


async def member_names(space: str) -> dict[str, str]:
    names: dict[str, str] = {}
    after: str | None = None
    try:
        for _ in range(50):
            fields: dict[str, Any] = {"space": space, "limit": 500}
            if after:
                fields["after"] = after
            result = await request("list_members", fields)
            for member in (result or {}).get("members") or []:
                account = member.get("account")
                if account:
                    names[account] = str(member.get("name") or account[:8])
            after = (result or {}).get("next")
            if not after:
                break
    except BotError as error:
        print(f"giveaway: could not list members: {error.code}", file=sys.stderr)
    return names


def pick_winners(pool: list[str], count: int) -> list[str]:
    return random_source.sample(pool, min(count, len(pool)))


def clear_timer(giveaway: LiveGiveaway) -> None:
    if giveaway.timer is not None:
        giveaway.timer.cancel()
        giveaway.timer = None


def arm_timer(giveaway: LiveGiveaway) -> None:
    clear_timer(giveaway)
    if giveaway.state.get("status") != "active":
        return

    left = (giveaway.state["ends_at_ms"] - time.time() * 1_000) / 1_000
    if left <= 0:
        asyncio.create_task(finish(giveaway))
        return

    giveaway.timer = asyncio.get_running_loop().call_later(left, arm_timer, giveaway)


async def finish(giveaway: LiveGiveaway) -> None:
    if giveaway.state.get("status") != "active":
        return

    giveaway.state["status"] = "ended"
    giveaway.state["ended_at_ms"] = int(time.time() * 1_000)
    giveaway.state["entrant_count"] = len(giveaway.entrants)

    pool = [account for account in giveaway.entrants if account != bot.account]
    picked = pick_winners(pool, giveaway.state["winners"])
    giveaway.state["winners_list"] = picked

    clear_timer(giveaway)
    try:
        await announce_winners(giveaway, picked, False)
    finally:
        by_message.pop(giveaway.state.get("message_id"), None)
        try:
            await save_giveaway(giveaway)
        except BotError as error:
            print(
                f"giveaway: could not save {giveaway.state['id']}: {error.code}",
                file=sys.stderr,
            )


async def announce_winners(
    giveaway: LiveGiveaway, picked: list[str], rerolled: bool
) -> None:
    state = giveaway.state
    names = await member_names(state["space"])
    mentions = (
        ", ".join(f"@{names.get(account) or account[:8]}" for account in picked)
        if picked
        else "no entrants"
    )

    text = "\n".join(
        [
            f"🎉 Giveaway {'rerolled' if rerolled else 'ended'}: {state['prize']}",
            f"Winners: {mentions}",
            f"Entries: {state['entrant_count']}",
            f"ID: {state['id']}",
        ]
    )

    ended_text = "\n".join(
        [
            f"🎉 Giveaway ended: {state['prize']}",
            f"Winner{'' if len(picked) == 1 else 's'}: {mentions} · "
            f"Entries: {state['entrant_count']}",
            f"ID: {state['id']}",
        ]
    )

    reply_fields: dict[str, Any] = {
        "space": state["space"],
        "channel": state["channel"],
        "text": text,
        "reply_to": state["message_id"],
    }
    if state.get("thread") is not None:
        reply_fields["thread"] = state["thread"]

    try:
        await request("send_message", reply_fields)
    except BotError as error:
        if error.code == "not_found":
            fallback_fields: dict[str, Any] = {
                "space": state["space"],
                "channel": state["channel"],
                "text": text,
            }
            if state.get("thread") is not None:
                fallback_fields["thread"] = state["thread"]
            try:
                await request("send_message", fallback_fields)
            except BotError as fallback:
                print(
                    f"giveaway: could not post the result for {state['id']}: {fallback.code}",
                    file=sys.stderr,
                )
        else:
            print(
                f"giveaway: could not reply to {state['id']}: {error.code}",
                file=sys.stderr,
            )

    try:
        await request(
            "edit_message",
            {
                "space": state["space"],
                "channel": state["channel"],
                "message_id": state["message_id"],
                "text": ended_text,
            },
        )
    except BotError as error:
        if error.code != "not_found":
            print(
                f"giveaway: could not edit {state['id']}: {error.code}",
                file=sys.stderr,
            )


async def start_giveaway(event: dict[str, Any], options: dict[str, Any]) -> None:
    prize = str(options.get("prize") or "").strip()
    duration = parse_duration(options.get("duration"))
    winners = parse_winner_count(options.get("winners"))

    if not prize or len(prize) > MAX_PRIZE:
        await ephemeral_reply(event, USAGE)
        return
    if not duration:
        await ephemeral_reply(event, f"Use 1s to 30d for duration. {USAGE}")
        return
    if not winners:
        await ephemeral_reply(
            event, f"Winners must be a whole number from 1 to {MAX_WINNERS}. {USAGE}"
        )
        return

    index = await load_index()
    if (
        len(index["items"]) >= MAX_ITEMS
        or index["total_bytes"] + NEW_GIVEAWAY_BYTES > SOFT_LIMIT_BYTES
    ):
        await ephemeral_reply(
            event,
            "The bot's storage is almost full. End old giveaways before starting "
            "another, or ask the operator to clear the bot's storage.",
        )
        return

    giveaway_id = random_id()
    while any(item.get("id") == giveaway_id for item in index["items"]):
        giveaway_id = random_id()

    creator = invoker_account(event)
    if not creator:
        await ephemeral_reply(event, "I could not tell who invoked this command.")
        return

    now = int(time.time() * 1_000)
    state = {
        "v": 1,
        "id": giveaway_id,
        "space": event["space"],
        "channel": event["channel"],
        "thread": event.get("thread"),
        "message_id": None,
        "creator": creator,
        "prize": prize,
        "duration_ms": duration,
        "winners": winners,
        "ends_at_ms": now + duration,
        "status": "active",
        "entrant_count": 0,
        "entrant_pages": 0,
        "winners_list": [],
        "created_at_ms": now,
        "ended_at_ms": None,
    }

    sent = await send_message(event, announcement_text(state))
    state["message_id"] = sent["message_id"]

    try:
        await request(
            "react",
            {
                "space": state["space"],
                "channel": state["channel"],
                "message_id": state["message_id"],
                "emoji": EMOJI,
            },
        )
    except BotError:
        try:
            await request(
                "delete_message",
                {
                    "space": state["space"],
                    "channel": state["channel"],
                    "message_id": state["message_id"],
                },
            )
        except BotError:
            pass
        raise

    giveaway = LiveGiveaway(state, [])
    try:
        async with index_lock:
            fresh = await load_index()
            if fresh["total_bytes"] + NEW_GIVEAWAY_BYTES > SOFT_LIMIT_BYTES:
                raise BotError("quota", "the bot's storage is almost full")
            upsert_index(fresh, giveaway)
            await kv_set(state_key(giveaway_id), state)
            await save_index(fresh)
    except BotError:
        await kv_delete(state_key(giveaway_id))
        try:
            await request(
                "delete_message",
                {
                    "space": state["space"],
                    "channel": state["channel"],
                    "message_id": state["message_id"],
                },
            )
        except BotError:
            pass
        raise

    giveaways[giveaway_id] = giveaway
    by_message[state["message_id"]] = giveaway_id
    arm_timer(giveaway)

    try:
        await ephemeral_reply(
            event,
            f"Giveaway {giveaway_id} started for {format_duration(duration)}. "
            f"React with {EMOJI} to enter.",
        )
    except BotError as error:
        print(
            f"giveaway: could not confirm {giveaway_id}: {error.code}",
            file=sys.stderr,
        )


async def end_giveaway(event: dict[str, Any], giveaway_id: str) -> None:
    giveaway = await load_live(giveaway_id)
    if giveaway is None:
        await ephemeral_reply(
            event,
            f"No giveaway with id {giveaway_id}. Use /giveaway list to see active ones.",
        )
        return
    if not can_manage(event, giveaway):
        await ephemeral_reply(
            event, "Only the member who started this giveaway can end it."
        )
        return
    if giveaway.state.get("status") != "active":
        await ephemeral_reply(event, f"Giveaway {giveaway_id} has already ended.")
        return

    await with_lock(giveaway_id, lambda: finish(giveaway))


async def reroll_giveaway(event: dict[str, Any], giveaway_id: str) -> None:
    giveaway = await load_live(giveaway_id)
    if giveaway is None:
        await ephemeral_reply(event, f"No giveaway with id {giveaway_id}.")
        return
    if not can_manage(event, giveaway):
        await ephemeral_reply(
            event, "Only the member who started this giveaway can reroll it."
        )
        return
    if giveaway.state.get("status") != "ended":
        await ephemeral_reply(
            event, f"End giveaway {giveaway_id} before rerolling it."
        )
        return

    async def work() -> None:
        previous = set(giveaway.state.get("winners_list") or [])
        pool = [
            account
            for account in giveaway.entrants
            if account != bot.account and account not in previous
        ]
        if not pool:
            await ephemeral_reply(event, "There are no other entrants to reroll from.")
            return

        picked = pick_winners(pool, giveaway.state["winners"])
        giveaway.state["winners_list"] = picked
        giveaway.state["ended_at_ms"] = int(time.time() * 1_000)
        await announce_winners(giveaway, picked, True)
        await save_giveaway(giveaway)

    await with_lock(giveaway_id, work)


async def list_giveaways(event: dict[str, Any]) -> None:
    index = await load_index()
    active = [
        item
        for item in index["items"]
        if item.get("status") == "active" and item.get("space") == event["space"]
    ]

    if not active:
        await bot.reply(event, "No active giveaways in this Space.")
        return

    lines = ["Active giveaways:"]
    for item in active:
        giveaway = await load_live(item["id"])
        state = giveaway.state if giveaway else {}
        left = (
            format_duration(state["ends_at_ms"] - time.time() * 1_000)
            if state
            else "an unknown time"
        )
        lines.append(
            f"• {item['id']} — {state.get('prize', 'a prize')} · ends in {left} · "
            f"{item.get('entries', 0)} entries"
        )

    await bot.reply(event, "\n".join(lines))


async def handle_command(event: dict[str, Any]) -> None:
    options = command_input(event)
    action = options["action"]

    if action == "start":
        await start_giveaway(event, options)
    elif action == "end":
        if not options.get("id"):
            await ephemeral_reply(event, USAGE)
            return
        await end_giveaway(event, str(options["id"]))
    elif action == "reroll":
        if not options.get("id"):
            await ephemeral_reply(event, USAGE)
            return
        await reroll_giveaway(event, str(options["id"]))
    elif action == "list":
        await list_giveaways(event)
    else:
        await ephemeral_reply(event, USAGE)


async def resume() -> None:
    index = await load_index()
    for item in index["items"]:
        if item.get("status") != "active":
            continue
        try:
            giveaway = await load_live(item["id"])
            if giveaway is None or giveaway.state.get("status") != "active":
                item["status"] = "missing"
                continue
            arm_timer(giveaway)
        except BotError as error:
            print(
                f"giveaway: could not resume {item.get('id')}: {error.code}",
                file=sys.stderr,
            )
    try:
        async with index_lock:
            await save_index(index)
    except BotError as error:
        print(f"giveaway: could not save the index: {error.code}", file=sys.stderr)


async def on_hello(_hello: dict[str, Any]) -> None:
    try:
        await request("register_commands", {"commands": [COMMAND]})
    except BotError as error:
        print(
            f"giveaway: could not register commands: {error.code}", file=sys.stderr
        )
    try:
        await resume()
    except BotError as error:
        print(f"giveaway: could not resume: {error.code}", file=sys.stderr)
    ready.set()


async def on_command(event: dict[str, Any]) -> None:
    if event.get("name") != COMMAND["name"]:
        return
    await ready.wait()
    try:
        await handle_command(event)
    except BotError as error:
        print(f"giveaway: command failed: {error.code}", file=sys.stderr)
        text = (
            "The bot's storage quota is full. Ask the operator to clear old giveaway state."
            if error.code == "quota"
            else "Something went wrong. Try again in a moment."
        )
        try:
            await ephemeral_reply(event, text)
        except BotError:
            pass


async def on_reaction(event: dict[str, Any], added: bool) -> None:
    if event.get("emoji") != EMOJI or not event.get("message_id"):
        return
    account = event.get("account")
    if not account:
        return
    await ready.wait()
    if account == bot.account:
        return

    giveaway_id = by_message.get(event["message_id"])
    if not giveaway_id:
        return

    async def work() -> None:
        giveaway = await load_live(giveaway_id)
        if giveaway is None or giveaway.state.get("status") != "active":
            return

        if added:
            if account in giveaway.entrants:
                return

            index = await load_index()
            if index["total_bytes"] + 80 > SOFT_LIMIT_BYTES:
                print(
                    f"giveaway: {giveaway_id} is not taking new entries; "
                    "storage is almost full",
                    file=sys.stderr,
                )
                return

            page: list[str]
            created = False
            if not giveaway.pages or len(giveaway.pages[-1]) >= PAGE_SIZE:
                page = []
                giveaway.pages.append(page)
                created = True
            else:
                page = giveaway.pages[-1]
            page.append(account)
            giveaway.entrants.add(account)

            try:
                await kv_set(page_key(giveaway_id, len(giveaway.pages) - 1), page)
                await save_giveaway(giveaway)
            except BotError:
                page.pop()
                giveaway.entrants.discard(account)
                if created:
                    giveaway.pages.pop()
                raise
            return

        for page_index, page in enumerate(giveaway.pages):
            if account not in page:
                continue
            page.remove(account)
            giveaway.entrants.discard(account)
            await kv_set(page_key(giveaway_id, page_index), page)
            await save_giveaway(giveaway)
            return

    await with_lock(giveaway_id, work)


async def main() -> None:
    bot.on("hello", on_hello)
    bot.on("command", on_command)
    bot.on("reaction_added", lambda event: on_reaction(event, True))
    bot.on("reaction_removed", lambda event: on_reaction(event, False))
    await bot.run()


if __name__ == "__main__":
    asyncio.run(main())
