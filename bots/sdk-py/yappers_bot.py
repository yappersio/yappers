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
import dataclasses
import inspect
import json
import os
import re
import sys
from typing import Any, Awaitable, Callable

MAX_LINE_BYTES = 256 * 1024

_EVENT_ALIASES = {"message": "message_created"}

_FORBIDDEN_KEYS = {"__proto__", "constructor", "prototype"}

# The most call ids the SDK remembers for `dedupe`.
_DEDUPE_CAPACITY = 1024

Handler = Callable[[Any], Any]


def _error_summary(error: BaseException) -> str:
    """A handler failure without its message or stack (content-free by design)."""
    name = type(error).__name__
    code = getattr(error, "code", None)
    return f"{name} {code}"[:80] if isinstance(code, str) and code else name


def _plain(value: Any) -> Any:
    """Dataclass builders (Embed, Button, Select) as the plain dicts the wire carries."""
    if dataclasses.is_dataclass(value) and not isinstance(value, type):
        return {key: _plain(item) for key, item in dataclasses.asdict(value).items()}
    if isinstance(value, list):
        return [_plain(item) for item in value]
    if isinstance(value, dict):
        return {key: _plain(item) for key, item in value.items()}
    return value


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


# An interval such as `5m`, `1h30m` or `1d`; anything else is a cron expression.
_INTERVAL = re.compile(r"^\s*(\d+[smhd])+\s*$")


def _cron_fields(name: str, spec: Any) -> dict[str, Any]:
    """A job's wire fields from ``(name, "5m" | "0 9 * * *" | {every|cron, tz, missed})``."""
    if not isinstance(name, str) or not name:
        raise BotError("invalid", "a scheduled job needs a name")
    if isinstance(spec, str):
        spec = {"every": spec} if _INTERVAL.match(spec) else {"cron": spec}
    if not isinstance(spec, dict):
        raise BotError("invalid", f"job {name} needs every or cron")
    fields: dict[str, Any] = {"name": name}
    for key in ("every", "cron", "tz", "missed"):
        if spec.get(key) is not None:
            fields[key] = spec[key]
    return fields


def create_bot(crons: list[dict[str, Any]] | None = None) -> "Bot":
    """Create a bot on the current stdin/stdout.

    Call this inside a running asyncio event loop, or call ``await bot.run()``
    before you need events. Handlers may be sync functions or coroutines.

    ``crons`` declares the bot's scheduled jobs: ``[{"name", "every": "5m" |
    "cron": "0 9 * * *", "tz"?, "missed"?, "run"}]``. The host keeps them and
    sends a ``tick`` when one is due.
    """
    bot = Bot(sys.stdin.buffer, sys.stdout.buffer, crons=crons)
    try:
        asyncio.get_running_loop()
    except RuntimeError:
        return bot
    bot._ensure_reader()
    return bot


class Bot:
    def __init__(
        self,
        input_stream: Any,
        output_stream: Any,
        crons: list[dict[str, Any]] | None = None,
    ) -> None:
        self._input = input_stream
        self._output = output_stream
        self._next_id = 1
        self._pending: dict[str, asyncio.Future[Any]] = {}
        self._handlers: dict[str, list[Handler]] = {}
        # Yapp update handlers: instance -> payload type -> handlers.
        self._yapp_handlers: dict[str, dict[str, list[Handler]]] = {}
        # Component handlers by custom-id prefix, and Yapp host methods per instance.
        self._component_handlers: dict[str, list[Handler]] = {}
        self._method_handlers: dict[str, dict[str, Handler]] = {}
        self._method_declarations: list[dict[str, Any]] = []
        self._dedupe_ids: dict[str, None] = {}
        self._declare_dirty = False
        self._reader_task: asyncio.Task[None] | None = None
        self._write_lock: asyncio.Lock | None = None
        self._handler_tasks: set[asyncio.Future[Any]] = set()
        self._closed = False
        self._stopping = False
        # Scheduled jobs: name -> {"fields", "run", "declared"}.
        self._crons: dict[str, dict[str, Any]] = {}
        for job in crons or []:
            spec = dict(job)
            run = spec.pop("run", None)
            name = spec.get("name")
            if not callable(run):
                raise BotError("invalid", f"job {name} needs a run function")
            if name in self._crons:
                raise BotError("invalid", f"job {name} is declared twice")
            self._crons[name] = {
                "fields": _cron_fields(name, spec),
                "run": run,
                "declared": True,
            }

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
        embeds: list[Any] | None = None,
        components: list[Any] | None = None,
        ephemeral: bool = False,
    ) -> "MessageRef":
        """Sends a message; `ephemeral` with `reply_to` a recent command invocation sends it
        to the invoker alone (as a DM)."""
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
        if embeds is not None:
            fields["embeds"] = _plain(embeds)
        if components is not None:
            fields["components"] = _plain(components)
        if ephemeral:
            fields["ephemeral"] = True
        result = await self._request("send_message", fields)
        return MessageRef(self, space, channel, result)

    async def edit_message(
        self,
        *,
        space: str,
        channel: str,
        message_id: str,
        text: str,
        embeds: list[Any] | None = None,
        components: list[Any] | None = None,
    ) -> Any:
        """Edits a message by its ids, replacing its text and rich parts."""
        fields: dict[str, Any] = {
            "space": space,
            "channel": channel,
            "message_id": message_id,
            "text": text,
        }
        if embeds is not None:
            fields["embeds"] = _plain(embeds)
        if components is not None:
            fields["components"] = _plain(components)
        return await self._request("edit_message", fields)

    async def reply(self, message: dict[str, Any], text: str) -> "MessageRef":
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

    async def get_member(self, *, space: str, account: str) -> dict[str, Any]:
        """One member of a Space now: name, owner and admin flags, role ids."""
        return await self._request("get_member", {"space": space, "account": account})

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
        """One Yapp's updates, dispatched on ``payload["type"]``, and its host methods."""
        return YappHandle(self, instance)

    def on_component(self, prefix: str, handler: Handler) -> "Bot":
        """Handles a component whose custom id starts with ``prefix``."""
        if not isinstance(prefix, str) or not prefix:
            raise BotError("invalid", "a custom-id prefix is required")
        if not callable(handler):
            raise BotError("invalid", "a component handler must be callable")
        self._component_handlers.setdefault(prefix, []).append(handler)
        self._declare()
        return self

    def dedupe(self, call_id: str) -> bool:
        """True the first time this call id is seen within the last 1024, false after."""
        if not isinstance(call_id, str) or not call_id:
            return False
        if call_id in self._dedupe_ids:
            self._dedupe_ids.pop(call_id)
            self._dedupe_ids[call_id] = None
            return False
        self._dedupe_ids[call_id] = None
        if len(self._dedupe_ids) > _DEDUPE_CAPACITY:
            self._dedupe_ids.pop(next(iter(self._dedupe_ids)))
        return True

    async def status(self) -> dict[str, Any]:
        """The host's counters: interactions received, delivered, replied, timed out and more."""
        return await self._request("status", {})

    async def cron(self, name: str, spec: Any, run: Handler) -> dict[str, Any]:
        """Schedules ``run`` at runtime: ``spec`` is "5m", "0 9 * * *" or a dict.

        The host keeps the job across restarts; after a restart its ticks reach
        ``run`` again only once this is called again (until then they reach
        ``bot.on("tick")``).
        """
        if not callable(run):
            raise BotError("invalid", f"job {name} needs a run function")
        fields = _cron_fields(name, spec)
        result = await self._request("schedule_set", fields)
        self._crons[name] = {"fields": fields, "run": run, "declared": False}
        return result

    async def remove_cron(self, name: str) -> dict[str, Any]:
        """Removes a scheduled job; returns ``{"removed": bool}``."""
        self._crons.pop(name, None)
        return await self._request("schedule_remove", {"name": name})

    async def crons(self) -> dict[str, Any]:
        """The host's scheduled jobs: ``{"jobs": [...], "max_jobs": n}``."""
        return await self._request("schedule_list", {})

    def _has_declared_crons(self) -> bool:
        return any(job["declared"] for job in self._crons.values())

    async def _declare_crons(self) -> None:
        jobs = [job["fields"] for job in self._crons.values() if job["declared"]]
        try:
            await self._request("schedule_declare", {"jobs": jobs})
        except BotError as error:
            self._log(f"could not declare scheduled jobs: {_error_summary(error)}")

    async def _dispatch_tick(self, event: dict[str, Any]) -> None:
        """Runs a tick's handlers (its job's ``run`` and ``bot.on("tick")``), then
        answers the host so the job may run again. A failing handler is logged
        and reported; the bot goes on."""
        handlers: list[Handler] = []
        job = self._crons.get(event.get("name"))
        if job is not None:
            handlers.append(job["run"])
        handlers.extend(self._handlers.get("tick", ()))
        error: str | None = "no_handler" if not handlers else None
        for handler in handlers:
            try:
                result = handler(event)
                if inspect.isawaitable(result):
                    await result
            except Exception as failure:
                error = _error_summary(failure)
                self._log(f"job {event.get('name')} failed: {error}")
        if error == "no_handler":
            self._log(f"tick for {event.get('name')} has no handler")
        fields: dict[str, Any] = {
            "name": event.get("name"),
            "tick": event.get("tick"),
            "ok": error is None,
        }
        if error is not None:
            fields["error"] = error
        try:
            await self._request("tick_done", fields)
        except BotError:
            pass

    async def _handle_stop(self, event: dict[str, Any]) -> None:
        """A graceful stop: the ``stop`` handlers get the host's grace, then the bot exits."""
        if self._stopping:
            return
        self._stopping = True
        grace = event.get("grace_ms")
        grace = grace if isinstance(grace, (int, float)) else 3000

        async def run_all() -> None:
            for handler in list(self._handlers.get("stop", ())):
                try:
                    result = handler(event)
                    if inspect.isawaitable(result):
                        await result
                except Exception as error:
                    self._log(f"handler for stop failed: {_error_summary(error)}")

        try:
            await asyncio.wait_for(run_all(), timeout=max(0, grace - 250) / 1000)
        except asyncio.TimeoutError:
            pass
        try:
            sys.stdout.flush()
            sys.stderr.flush()
        finally:
            os._exit(0)

    def _declare(self) -> None:
        """Tells the host what this script registered; called on every change."""
        try:
            loop = asyncio.get_running_loop()
        except RuntimeError:
            self._declare_dirty = True
            return
        self._declare_dirty = False
        loop.create_task(self._send_declaration())

    async def _send_declaration(self) -> None:
        try:
            await self._request(
                "declare_host",
                {
                    "components": list(self._component_handlers),
                    "yapp": list(self._method_declarations),
                },
            )
        except BotError as error:
            self._log(f"could not declare handlers: {_error_summary(error)}")

    def _dispatch_interaction(self, event: dict[str, Any]) -> None:
        interaction = Interaction(self, event)
        if event.get("kind") == "yapp_call" and not _safe_payload(
            event.get("params")
        ):
            self._log("ignored a Yapp call whose params are not plain data")
            asyncio.ensure_future(interaction.error("invalid_params"))
            return

        handlers: list[Handler] = []
        if event.get("kind") == "component":
            custom_id = event.get("custom_id")
            if isinstance(custom_id, str):
                for prefix, registered in self._component_handlers.items():
                    if custom_id.startswith(prefix):
                        handlers.extend(registered)
        elif event.get("kind") == "yapp_call":
            instance = event.get("instance")
            method = event.get("method")
            if isinstance(instance, str) and isinstance(method, str):
                handler = self._method_handlers.get(instance, {}).get(method)
                if handler is not None:
                    handlers.append(handler)
        handlers.extend(self._handlers.get("interaction", ()))

        if not handlers:
            self._log(
                f"interaction {event.get('kind')!r} reached no registered handler"
            )
            asyncio.ensure_future(interaction.error("unknown_method"))
            return
        for handler in list(handlers):
            try:
                result = handler(interaction)
            except Exception as error:
                self._log(f"interaction handler failed: {_error_summary(error)}")
                asyncio.ensure_future(interaction.error("internal"))
                continue
            if inspect.isawaitable(result):
                self._watch_interaction_handler(result, interaction)

    def _watch_interaction_handler(
        self, awaitable: Awaitable[Any], interaction: "Interaction"
    ) -> None:
        task = asyncio.ensure_future(awaitable)
        self._handler_tasks.add(task)

        def done(finished: asyncio.Future[Any]) -> None:
            self._handler_tasks.discard(finished)
            if finished.cancelled():
                return
            error = finished.exception()
            if error is not None:
                self._log(f"interaction handler failed: {_error_summary(error)}")
                asyncio.ensure_future(interaction.error("internal"))

        task.add_done_callback(done)

    async def _interaction_reply(
        self, interaction: "Interaction", answer: dict[str, Any]
    ) -> Any:
        return await self._request(
            "interaction_reply",
            {
                "space": interaction.space,
                "sender": interaction.sender,
                "call_id": interaction.call_id,
                **answer,
            },
        )

    def _ensure_reader(self) -> None:
        if self._reader_task is None:
            loop = asyncio.get_running_loop()
            self._write_lock = asyncio.Lock()
            self._reader_task = loop.create_task(self._read_loop())
            if self._declare_dirty and (
                self._component_handlers or self._method_declarations
            ):
                self._declare_dirty = False
                loop.create_task(self._send_declaration())

    @property
    def kv(self) -> "KeyValueStore":
        """The bot's own key-value storage on the server: sealed, kept across restarts, 256 MiB
        unless the operator set another total."""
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
            # Declared jobs replace the ones an earlier run declared (the hello counts those).
            declared_before = message.get("declared_crons")
            if self._has_declared_crons() or (
                isinstance(declared_before, int) and declared_before > 0
            ):
                self._watch_handler(self._declare_crons(), "schedule_declare")
            # The host forgets declarations when a script starts; register them again.
            if self._component_handlers or self._method_declarations:
                self._declare()
        elif message_type == "reply":
            self._handle_reply(message)
        elif message_type == "event":
            event_name = message.get("event")
            if isinstance(event_name, str) and event_name:
                if event_name == "interaction":
                    self._dispatch_interaction(message)
                    return
                if event_name == "tick":
                    self._watch_handler(self._dispatch_tick(message), "tick")
                    return
                if event_name == "stop":
                    self._watch_handler(self._handle_stop(message), "stop")
                    return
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
            except Exception as error:
                self._log(f"handler for {event_name} failed: {_error_summary(error)}")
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
            except Exception as error:
                self._log(
                    f"Yapp handler for {update_type} failed: {_error_summary(error)}"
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
            self._log(f"handler for {event_name} failed: {_error_summary(error)}")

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
    """`bot.yapp(instance)`: update handlers by ``payload["type"]`` and host methods."""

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

    def handle(
        self,
        method: str,
        handler: Handler,
        *,
        roles: list[str] | None = None,
        params: dict[str, Any] | None = None,
        cooldown_ms: int = 0,
    ) -> "YappHandle":
        """Answers ``webxdc.host.call(method, params)`` for this instance."""
        if not isinstance(method, str) or not method:
            raise BotError("invalid", "a Yapp method is required")
        if not callable(handler):
            raise BotError("invalid", "a Yapp method handler must be callable")
        self._bot._method_handlers.setdefault(self._instance, {})[method] = handler
        self._bot._method_declarations = [
            declaration
            for declaration in self._bot._method_declarations
            if not (
                declaration.get("instance") == self._instance
                and declaration.get("method") == method
            )
        ]
        declaration: dict[str, Any] = {
            "instance": self._instance,
            "method": method,
        }
        if roles is not None:
            declaration["roles"] = roles
        if params is not None:
            declaration["params"] = params
        if cooldown_ms:
            declaration["cooldown_ms"] = cooldown_ms
        self._bot._method_declarations.append(declaration)
        self._bot._declare()
        return self


class Interaction:
    """One verified interaction; answer once with ack, reply, result or error."""

    def __init__(self, bot: Bot, event: dict[str, Any]) -> None:
        self._bot = bot
        self.event = event
        self.kind = event.get("kind")
        self.space = event.get("space")
        self.channel = event.get("channel")
        self.call_id = event.get("call_id")
        self.sender = event.get("sender")
        self.sender_addr = event.get("sender_addr")
        self.sender_device = event.get("sender_device")
        self.roles = event.get("roles") or []
        self.message = event.get("message")
        self.custom_id = event.get("custom_id")
        self.values = event.get("values")
        self.instance = event.get("instance")
        self.method = event.get("method")
        self.params = event.get("params")

    @property
    def callId(self) -> Any:
        """The call id, in the JavaScript SDK's spelling too."""
        return self.call_id

    async def ack(self) -> Any:
        """Takes the interaction; answer through an edit or a reply if there is one."""
        return await self._bot._interaction_reply(self, {"ack": True})

    async def reply(
        self,
        *,
        ephemeral: str | dict[str, Any] | None = None,
    ) -> Any:
        """A message only the caller sees: text or ``{"text": ..., "embeds": [...]}``."""
        if ephemeral is None:
            return await self.ack()
        value = {"text": ephemeral} if isinstance(ephemeral, str) else ephemeral
        return await self._bot._interaction_reply(self, {"ephemeral": value})

    async def result(self, value: Any) -> Any:
        """A Yapp call's result (a plain JSON value, at most 64 KiB)."""
        return await self._bot._interaction_reply(self, {"result": value})

    async def error(self, code: str) -> Any:
        """One code of the closed set."""
        return await self._bot._interaction_reply(self, {"error": code})


class MessageRef(dict):
    """A sent message's ids, with ``await msg.edit(...)`` to change it."""

    def __init__(
        self,
        bot: Bot,
        space: str,
        channel: str,
        result: dict[str, Any] | None,
    ) -> None:
        super().__init__(result or {})
        self._bot = bot
        self._space = space
        self._channel = channel

    async def edit(
        self,
        *,
        text: str,
        embeds: list[Any] | None = None,
        components: list[Any] | None = None,
    ) -> Any:
        return await self._bot.edit_message(
            space=self._space,
            channel=self._channel,
            message_id=self.get("message_id"),
            text=text,
            embeds=embeds,
            components=components,
        )


class KeyValueStore:
    """`bot.kv`: keys are 1-128 UTF-8 bytes, a value is any JSON up to 64 KiB,
    256 MiB in total unless the operator set another. A full store (or disk)
    raises BotError with code `quota`."""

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


@dataclasses.dataclass
class EmbedField:
    """One field of an embed."""

    name: str
    value: str
    inline: bool = False


@dataclasses.dataclass
class Embed:
    """One embed card. ``color`` is an accent 0 to 7, ``#rrggbb`` or ``0xRRGGBB``."""

    title: str | None = None
    description: str | None = None
    url: str | None = None
    color: int | str | None = None
    fields: list[EmbedField] = dataclasses.field(default_factory=list)
    footer: str | None = None
    thumbnail: int | None = None
    timestamp_ms: int | None = None


@dataclasses.dataclass
class Button:
    """One button: ``custom_id`` for a press, or ``url`` for a link style."""

    label: str
    style: str | int | None = None
    custom_id: str | None = None
    url: str | None = None
    disabled: bool = False


@dataclasses.dataclass
class SelectOption:
    """One option of a select menu."""

    label: str
    value: str
    description: str | None = None


@dataclasses.dataclass
class Select:
    """One select menu: the member chooses ``min`` to ``max`` of its options."""

    custom_id: str
    options: list[SelectOption] = dataclasses.field(default_factory=list)
    placeholder: str | None = None
    min: int | None = None
    max: int | None = None
    disabled: bool = False


@dataclasses.dataclass
class ComponentRow:
    """Up to five buttons, or exactly one select menu."""

    buttons: list[Button] = dataclasses.field(default_factory=list)
    select: Select | None = None
