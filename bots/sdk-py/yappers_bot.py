"""A small, dependency-free SDK for yappers-server bots.

The server speaks one JSON object per line over stdin and stdout. A bot is a
normal async Python program:

    import asyncio
    from yappers_bot import create_bot

    async def main():
        bot = create_bot()

        async def echo(event):
            if event["name"] == "echo":
                await bot.reply(event, event["args"])

        bot.on("command", echo)
        await bot.run()

    asyncio.run(main())
"""

from __future__ import annotations

import asyncio
import inspect
import json
import os
import sys
import traceback
from typing import Any, Awaitable, Callable

MAX_LINE_BYTES = 256 * 1024

_EVENT_ALIASES = {"message": "message_created"}

_FORBIDDEN_KEYS = {"__proto__", "constructor", "prototype"}

Handler = Callable[[dict[str, Any]], Any]


def _safe_payload(value: Any, depth: int = 0) -> bool:
    """A Yapp payload is data, never code: plain dicts and lists, at most eight
    levels deep, with no key that could reach an object's prototype."""
    if depth > 8:
        return False
    if isinstance(value, list):
        return all(_safe_payload(item, depth + 1) for item in value)
    if isinstance(value, dict):
        for key, item in value.items():
            if not isinstance(key, str) or key in _FORBIDDEN_KEYS:
                return False
            if not _safe_payload(item, depth + 1):
                return False
        return True
    return value is None or isinstance(value, (str, int, float, bool))


class BotError(Exception):
    """A request failed, or the SDK refused to send it."""

    def __init__(
        self,
        code: str,
        message: str | None = None,
        reply: dict[str, Any] | None = None,
    ) -> None:
        super().__init__(message or code)
        self.code = code
        self.message = message or code
        self.reply = reply


def create_bot() -> "Bot":
    """Create a bot on the current stdin/stdout.

    Call this inside a running asyncio event loop, or call ``await bot.run()``
    before you need events. Handlers may be sync functions or coroutines.
    """
    bot = Bot(sys.stdin.buffer, sys.stdout.buffer)
    try:
        asyncio.get_running_loop()
    except RuntimeError:
        return bot
    bot._ensure_reader()
    return bot


class Bot:
    def __init__(self, input_stream: Any, output_stream: Any) -> None:
        self._input = input_stream
        self._output = output_stream
        self._next_id = 1
        self._pending: dict[str, asyncio.Future[Any]] = {}
        self._handlers: dict[str, list[Handler]] = {}
        # Yapp update handlers: instance -> payload type -> handlers.
        self._yapp_handlers: dict[str, dict[str, list[Handler]]] = {}
        self._reader_task: asyncio.Task[None] | None = None
        self._write_lock: asyncio.Lock | None = None
        self._handler_tasks: set[asyncio.Future[Any]] = set()
        self._closed = False

        self.hello: dict[str, Any] | None = None
        self.name: str | None = None
        self.account: str | None = None
        self.spaces: list[dict[str, Any]] = []

    def on(self, event_name: str, handler: Handler) -> "Bot":
        """Listen for an event. "message" aliases "message_created"."""
        name = _EVENT_ALIASES.get(event_name, event_name)
        self._handlers.setdefault(name, []).append(handler)
        return self

    async def run(self) -> None:
        """Read from the server until stdin closes."""
        self._ensure_reader()
        assert self._reader_task is not None
        await self._reader_task

    async def send(
        self,
        *,
        space: str,
        channel: str,
        text: str,
        thread: str | None = None,
        reply_to: str | None = None,
        files: list[str] | None = None,
        sticker: dict[str, Any] | None = None,
    ) -> dict[str, Any]:
        fields: dict[str, Any] = {
            "space": space,
            "channel": channel,
            "text": text,
        }
        if thread is not None:
            fields["thread"] = thread
        if reply_to is not None:
            fields["reply_to"] = reply_to
        if files is not None:
            fields["files"] = files
        if sticker is not None:
            fields["sticker"] = sticker
        return await self._request("send_message", fields)

    async def reply(self, message: dict[str, Any], text: str) -> dict[str, Any]:
        """Reply to the event (or command) you received from a handler."""
        event = message or {}
        inner = event.get("message")
        if not isinstance(inner, dict):
            inner = event
        return await self.send(
            space=event.get("space") or inner.get("space"),
            channel=event.get("channel") or inner.get("channel"),
            thread=event.get("thread") or inner.get("thread"),
            text=text,
            reply_to=inner.get("id") or inner.get("message_id"),
        )

    async def react(
        self,
        *,
        space: str,
        channel: str,
        message_id: str,
        emoji: str,
    ) -> Any:
        return await self._request(
            "react",
            {
                "space": space,
                "channel": channel,
                "message_id": message_id,
                "emoji": emoji,
            },
        )

    async def create_thread(
        self,
        *,
        space: str,
        channel: str,
        title: str,
        text: str,
        anchor: str | None = None,
    ) -> Any:
        fields: dict[str, Any] = {
            "space": space,
            "channel": channel,
            "title": title,
            "text": text,
        }
        if anchor is not None:
            fields["anchor"] = anchor
        return await self._request("create_thread", fields)

    async def timeout(
        self,
        *,
        space: str,
        account: str,
        seconds: int,
        reason: str | None = None,
    ) -> Any:
        fields: dict[str, Any] = {
            "space": space,
            "account": account,
            "seconds": seconds,
        }
        if reason is not None:
            fields["reason"] = reason
        return await self._request("timeout", fields)

    async def kick(
        self,
        *,
        space: str,
        account: str,
        reason: str | None = None,
    ) -> Any:
        fields: dict[str, Any] = {"space": space, "account": account}
        if reason is not None:
            fields["reason"] = reason
        return await self._request("kick", fields)

    async def ban(
        self,
        *,
        space: str,
        account: str,
        reason: str | None = None,
    ) -> Any:
        fields: dict[str, Any] = {"space": space, "account": account}
        if reason is not None:
            fields["reason"] = reason
        return await self._request("ban", fields)

    async def register_commands(self, commands: list[dict[str, Any]]) -> Any:
        return await self._request("register_commands", {"commands": commands})

    async def set_profile(
        self,
        *,
        name: str | None = None,
        about: str | None = None,
    ) -> Any:
        fields: dict[str, Any] = {}
        if name is not None:
            fields["name"] = name
        if about is not None:
            fields["about"] = about
        return await self._request("set_profile", fields)

    async def list_members(
        self,
        *,
        space: str,
        after: str | None = None,
        limit: int | None = None,
    ) -> dict[str, Any]:
        fields: dict[str, Any] = {"space": space}
        if after is not None:
            fields["after"] = after
        if limit is not None:
            fields["limit"] = limit
        return await self._request("list_members", fields)

    async def get_message(
        self,
        *,
        space: str,
        channel: str,
        message_id: str,
    ) -> dict[str, Any]:
        return await self._request(
            "get_message",
            {
                "space": space,
                "channel": channel,
                "message_id": message_id,
            },
        )

    async def send_yapp(
        self,
        *,
        space: str,
        channel: str,
        yapp: str,
        title: str | None = None,
    ) -> dict[str, Any]:
        """Post a Yapp: a catalog id, or ``package:<path to a .xdc>`` in the package."""
        fields: dict[str, Any] = {"space": space, "channel": channel, "yapp": yapp}
        if title is not None:
            fields["title"] = title
        return await self._request("send_yapp", fields)

    async def update_yapp(
        self, instance: str, payload: Any
    ) -> dict[str, Any]:
        """Write one update into a Yapp as the bot."""
        return await self._request(
            "update_yapp", {"instance": instance, "payload": payload}
        )

    async def send_poll(
        self,
        *,
        space: str,
        channel: str,
        question: str,
        options: list[str],
        duration_s: int,
        multi: bool = False,
    ) -> dict[str, Any]:
        """Create a native poll (2 to 10 options)."""
        return await self._request(
            "send_poll",
            {
                "space": space,
                "channel": channel,
                "question": question,
                "options": options,
                "duration_s": duration_s,
                "multi": multi,
            },
        )

    async def subscribe(
        self,
        *,
        channels: list[str] | None = None,
        events: list[str] | None = None,
    ) -> dict[str, Any]:
        """Replace this script's event filter; no fields means everything again."""
        fields: dict[str, Any] = {}
        if channels is not None:
            fields["channels"] = channels
        if events is not None:
            fields["events"] = events
        return await self._request("subscribe", fields)

    def yapp(self, instance: str) -> "YappHandle":
        """One Yapp's updates, dispatched on ``payload["type"]``."""
        return YappHandle(self, instance)

    def _ensure_reader(self) -> None:
        if self._reader_task is None:
            loop = asyncio.get_running_loop()
            self._write_lock = asyncio.Lock()
            self._reader_task = loop.create_task(self._read_loop())

    @property
    def kv(self) -> "KeyValueStore":
        """The bot's own key-value storage on the server: sealed, kept across restarts, 1 MiB."""
        return KeyValueStore(self)

    async def _request(self, type_name: str, fields: dict[str, Any]) -> Any:
        self._ensure_reader()
        if self._closed:
            raise BotError(
                "connection_closed", "the server closed its end of the pipe"
            )

        request_id = str(self._next_id)
        self._next_id += 1
        request = {"v": 1, "type": type_name, **fields, "id": request_id}
        payload = self._encode(request)

        loop = asyncio.get_running_loop()
        future: asyncio.Future[Any] = loop.create_future()
        self._pending[request_id] = future

        assert self._write_lock is not None
        try:
            async with self._write_lock:
                await asyncio.to_thread(self._write_bytes, payload + b"\n")
        except OSError as error:
            self._pending.pop(request_id, None)
            self._closed = True
            raise BotError(
                "connection_closed",
                f"could not write to the server: {error}",
            ) from error
        except BaseException:
            self._pending.pop(request_id, None)
            raise

        try:
            return await future
        finally:
            self._pending.pop(request_id, None)

    async def _read_loop(self) -> None:
        while True:
            try:
                raw = await asyncio.to_thread(self._input.readline)
            except (OSError, ValueError) as error:
                self._log(f"stdin read failed: {error}")
                break

            if not raw:
                break

            if isinstance(raw, str):
                raw = raw.encode("utf-8")

            if len(raw) > MAX_LINE_BYTES:
                self._log("ignored an input line past the 256 KiB limit")
                continue

            await self._handle_line(raw)

        self._closed = True
        for future in list(self._pending.values()):
            if not future.done():
                future.set_exception(
                    BotError(
                        "connection_closed",
                        "the server closed before sending a reply",
                    )
                )
        self._pending.clear()
        # The server stopped this bot: end now, even with tasks or threads still running, so a
        # stopped bot never lingers.
        try:
            sys.stdout.flush()
            sys.stderr.flush()
        finally:
            os._exit(0)

    async def _handle_line(self, raw: bytes) -> None:
        try:
            line = raw.decode("utf-8").strip()
        except UnicodeDecodeError:
            self._log("ignored a line that was not valid UTF-8")
            return

        if not line:
            return

        try:
            message = json.loads(line)
        except json.JSONDecodeError:
            self._log("ignored a line that was not valid JSON")
            return

        if not isinstance(message, dict):
            return
        if message.get("v") is not None and message.get("v") != 1:
            self._log(f"ignored protocol version {message.get('v')!r}")
            return

        message_type = message.get("type")
        if message_type == "ping":
            await self._write_object(
                {"v": 1, "type": "pong", "t": message.get("t", 0)}
            )
        elif message_type == "hello":
            self.hello = message
            self.name = message.get("bot")
            self.account = message.get("account")
            spaces = message.get("spaces")
            self.spaces = spaces if isinstance(spaces, list) else []
            self._dispatch("hello", message)
        elif message_type == "reply":
            self._handle_reply(message)
        elif message_type == "event":
            event_name = message.get("event")
            if isinstance(event_name, str) and event_name:
                self._dispatch(event_name, message)
                if event_name == "message_created":
                    self._dispatch("message", message)
                if event_name == "yapp_update":
                    self._dispatch_yapp(message)
        else:
            self._log(f"ignored unknown message type {message_type!r}")

    def _handle_reply(self, message: dict[str, Any]) -> None:
        future = self._pending.get(message.get("id"))
        if future is None or future.done():
            return

        if message.get("ok") is True:
            future.set_result(message.get("result"))
            return

        code = message.get("error") or "internal"
        future.set_exception(
            BotError(code, message.get("message") or code, message)
        )

    def _dispatch(self, event_name: str, event: dict[str, Any]) -> None:
        for handler in list(self._handlers.get(event_name, ())):
            try:
                result = handler(event)
            except Exception:
                self._log(
                    f"handler for {event_name} failed:\n{traceback.format_exc()}"
                )
                continue

            if inspect.isawaitable(result):
                self._watch_handler(result, event_name)

    def _dispatch_yapp(self, event: dict[str, Any]) -> None:
        instance = event.get("instance")
        if not isinstance(instance, str) or not instance:
            return
        payload = event.get("payload")
        if not _safe_payload(payload):
            self._log("ignored a Yapp payload that is not plain data")
            return
        if not isinstance(payload, dict):
            return
        update_type = payload.get("type")
        if not isinstance(update_type, str) or not update_type:
            return
        handlers = self._yapp_handlers.get(instance, {}).get(update_type, ())
        for handler in list(handlers):
            try:
                result = handler(payload, event)
            except Exception:
                self._log(
                    f"Yapp handler for {update_type} failed:\n{traceback.format_exc()}"
                )
                continue
            if inspect.isawaitable(result):
                self._watch_handler(result, f"yapp_update:{update_type}")

    def _watch_handler(self, awaitable: Awaitable[Any], event_name: str) -> None:
        task = asyncio.ensure_future(awaitable)
        self._handler_tasks.add(task)
        task.add_done_callback(
            lambda done: self._handler_done(done, event_name)
        )

    def _handler_done(self, task: asyncio.Future[Any], event_name: str) -> None:
        self._handler_tasks.discard(task)
        if task.cancelled():
            return
        error = task.exception()
        if error is not None:
            text = "".join(
                traceback.format_exception(type(error), error, error.__traceback__)
            )
            self._log(f"handler for {event_name} failed:\n{text}")

    def _encode(self, message: dict[str, Any]) -> bytes:
        try:
            payload = json.dumps(
                message, ensure_ascii=False, separators=(",", ":")
            ).encode("utf-8")
        except (TypeError, ValueError) as error:
            raise BotError(
                "invalid", f"request is not JSON-serializable: {error}"
            ) from error

        if len(payload) > MAX_LINE_BYTES:
            raise BotError(
                "line_too_large",
                f"request is {len(payload)} bytes; a protocol line may be at most "
                f"{MAX_LINE_BYTES}",
            )
        return payload

    async def _write_object(self, message: dict[str, Any]) -> None:
        payload = self._encode(message)
        assert self._write_lock is not None
        try:
            async with self._write_lock:
                await asyncio.to_thread(self._write_bytes, payload + b"\n")
        except OSError:
            self._closed = True

    def _write_bytes(self, data: bytes) -> None:
        self._output.write(data)
        self._output.flush()

    def _log(self, text: str) -> None:
        try:
            sys.stderr.write(f"[yappers-bot] {text}\n")
            sys.stderr.flush()
        except Exception:
            pass


class YappHandle:
    """`bot.yapp(instance)`: handlers for one Yapp's updates, by `payload["type"]`."""

    def __init__(self, bot: Bot, instance: str) -> None:
        self._bot = bot
        self._instance = instance

    def on(self, update_type: str, handler: Handler) -> "YappHandle":
        if not isinstance(update_type, str) or not update_type:
            raise BotError("invalid", "a Yapp update type is required")
        if not callable(handler):
            raise BotError("invalid", "a Yapp handler must be callable")
        by_type = self._bot._yapp_handlers.setdefault(self._instance, {})
        by_type.setdefault(update_type, []).append(handler)
        return self


class KeyValueStore:
    """`bot.kv`: keys are 1-128 UTF-8 bytes, a value is any JSON up to 64 KiB, 1 MiB in total.
    A full store raises BotError with code `quota`."""

    def __init__(self, bot: Any) -> None:
        self._bot = bot

    async def get(self, key: str) -> Any:
        """The stored value, or None."""
        result = await self._bot._request("kv_get", {"key": key})
        return (result or {}).get("value")

    async def set(self, key: str, value: Any) -> Any:
        return await self._bot._request("kv_set", {"key": key, "value": value})

    async def delete(self, key: str) -> Any:
        return await self._bot._request("kv_delete", {"key": key})

    async def list(
        self,
        *,
        prefix: str | None = None,
        after: str | None = None,
        limit: int | None = None,
    ) -> dict[str, Any]:
        """`{"keys": [...], "next": <key or None>}`; pass `next` as `after` for the next page."""
        fields: dict[str, Any] = {}
        if prefix is not None:
            fields["prefix"] = prefix
        if after is not None:
            fields["after"] = after
        if limit is not None:
            fields["limit"] = limit
        return await self._bot._request("kv_list", fields)
