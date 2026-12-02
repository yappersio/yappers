from __future__ import annotations

import json
import queue
import subprocess
import sys
import threading
import unittest
from pathlib import Path
from typing import Any

ROOT = Path(__file__).resolve().parent
if str(ROOT) not in sys.path:
    sys.path.insert(0, str(ROOT))

from yappers_bot import MAX_LINE_BYTES

FIXTURE = ROOT / "fixture.py"
CRON_FIXTURE = ROOT / "cron_fixture.py"


class FakeServer:
    def __init__(self, fixture: Path = FIXTURE) -> None:
        self.process = subprocess.Popen(
            [sys.executable, "-I", str(fixture)],
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            cwd=str(ROOT),
        )
        self._lines: queue.Queue[bytes | None] = queue.Queue()
        self._stderr: list[bytes] = []

        threading.Thread(target=self._read_stdout, daemon=True).start()
        threading.Thread(target=self._read_stderr, daemon=True).start()

    def _read_stdout(self) -> None:
        assert self.process.stdout is not None
        while True:
            line = self.process.stdout.readline()
            if not line:
                break
            self._lines.put(line)
        self._lines.put(None)

    def _read_stderr(self) -> None:
        assert self.process.stderr is not None
        while True:
            chunk = self.process.stderr.readline()
            if not chunk:
                break
            self._stderr.append(chunk)

    def stderr_text(self) -> str:
        return b"".join(self._stderr).decode("utf-8", "replace")

    def send(self, message: dict[str, Any]) -> None:
        assert self.process.stdin is not None
        line = json.dumps(
            message, ensure_ascii=False, separators=(",", ":")
        ).encode("utf-8")
        self.process.stdin.write(line + b"\n")
        self.process.stdin.flush()

    def next_line(self, timeout: float = 5.0) -> bytes:
        try:
            line = self._lines.get(timeout=timeout)
        except queue.Empty:
            raise AssertionError(
                f"timed out waiting for the bot; stderr:\n{self.stderr_text()}"
            ) from None

        if line is None:
            raise AssertionError(
                "bot exited before sending a line; stderr:\n"
                f"{self.stderr_text()}"
            )
        return line

    def next_json(self, timeout: float = 5.0) -> dict[str, Any]:
        line = self.next_line(timeout).rstrip(b"\r\n")
        if len(line) > MAX_LINE_BYTES:
            raise AssertionError(f"bot sent an oversized line: {len(line)} bytes")
        return json.loads(line.decode("utf-8"))

    def expect_no_line(self, timeout: float = 0.25) -> None:
        try:
            line = self._lines.get(timeout=timeout)
        except queue.Empty:
            return

        if line is None:
            raise AssertionError(
                f"bot exited unexpectedly; stderr:\n{self.stderr_text()}"
            )
        raise AssertionError(f"unexpected bot line: {line[:300]!r}")

    def close(self) -> None:
        if self.process.poll() is not None:
            return
        try:
            assert self.process.stdin is not None
            self.process.stdin.close()
        except OSError:
            pass
        self.process.terminate()
        try:
            self.process.wait(timeout=2)
        except subprocess.TimeoutExpired:
            self.process.kill()
            self.process.wait(timeout=2)

        for stream in (
            self.process.stdin,
            self.process.stdout,
            self.process.stderr,
        ):
            if stream is not None:
                try:
                    stream.close()
                except OSError:
                    pass


def message(text: str = "hello") -> dict[str, Any]:
    return {
        "id": "message-1",
        "author": {
            "account": "b" * 64,
            "name": "Ada",
            "bot": False,
        },
        "text": text,
        "reply_to": None,
        "attachments": [],
        "created_at_ms": 0,
    }


def message_event(text: str = "hello") -> dict[str, Any]:
    return {
        "v": 1,
        "type": "event",
        "event": "message_created",
        "space": "space-1",
        "channel": "channel-1",
        "thread": None,
        "message": message(text),
        "future_field": "ignored",
    }


def command_event(name: str, args: str = "") -> dict[str, Any]:
    return {
        "v": 1,
        "type": "event",
        "event": "command",
        "space": "space-1",
        "channel": "channel-1",
        "thread": None,
        "name": name,
        "args": args,
        "message": message(f"/{name} {args}".strip()),
    }


class SDKTests(unittest.TestCase):
    def setUp(self) -> None:
        self.server = FakeServer()
        self.addCleanup(self.server.close)

    def handshake(self) -> dict[str, Any]:
        self.server.send(
            {
                "v": 1,
                "type": "hello",
                "bot": "testbot",
                "account": "a" * 64,
                "spaces": [{"id": "space-1", "name": "Test Space"}],
                "future_field": {"ignored": True},
            }
        )

        request = self.server.next_json()
        self.assertEqual(request["v"], 1)
        self.assertEqual(request["type"], "set_profile")
        self.assertEqual(request["about"], "hello:testbot:1")
        self.assertIsInstance(request["id"], str)

        self.server.send(
            {
                "v": 1,
                "type": "reply",
                "id": request["id"],
                "ok": True,
                "result": {},
            }
        )
        return request

    def test_hello_is_stored_and_sent_to_the_handler(self) -> None:
        self.handshake()
        self.server.expect_no_line()

    def test_event_reaches_handler_and_ok_reply_resolves_request(self) -> None:
        self.handshake()
        self.server.send(message_event("hi there"))

        request = self.server.next_json()
        self.assertEqual(request["type"], "send_message")
        self.assertEqual(request["space"], "space-1")
        self.assertEqual(request["channel"], "channel-1")
        self.assertEqual(request["text"], "saw:hi there")

        self.server.send(
            {
                "v": 1,
                "type": "reply",
                "id": request["id"],
                "ok": True,
                "result": {"message_id": "sent-42"},
            }
        )

        follow_up = self.server.next_json()
        self.assertEqual(follow_up["type"], "set_profile")
        self.assertEqual(follow_up["about"], "sent:sent-42")

    def test_error_reply_rejects_request_with_its_code(self) -> None:
        self.handshake()
        self.server.send(command_event("error"))

        request = self.server.next_json()
        self.assertEqual(request["type"], "send_message")
        self.assertEqual(request["text"], "please fail")

        self.server.send(
            {
                "v": 1,
                "type": "reply",
                "id": request["id"],
                "ok": False,
                "error": "rate_limited",
                "message": "too many commands",
            }
        )

        follow_up = self.server.next_json()
        self.assertEqual(follow_up["type"], "set_profile")
        self.assertEqual(follow_up["about"], "error:rate_limited")

    def test_kv_sends_the_kv_requests_and_reads_their_results(self) -> None:
        self.handshake()
        self.server.send(command_event("kv"))

        def answer(request: dict[str, Any], result: Any) -> None:
            self.server.send(
                {"v": 1, "type": "reply", "id": request["id"], "ok": True, "result": result}
            )

        put = self.server.next_json()
        self.assertEqual(put["type"], "kv_set")
        self.assertEqual(put["key"], "score:ada")
        self.assertEqual(put["value"], {"points": 3})
        answer(put, {})

        get = self.server.next_json()
        self.assertEqual(get["type"], "kv_get")
        answer(get, {"value": {"points": 3}})

        listing = self.server.next_json()
        self.assertEqual(listing["type"], "kv_list")
        self.assertEqual(listing["prefix"], "score:")
        self.assertEqual(listing["limit"], 10)
        self.assertNotIn("after", listing)
        answer(listing, {"keys": ["score:ada"], "next": None})

        delete = self.server.next_json()
        self.assertEqual(delete["type"], "kv_delete")
        self.assertEqual(delete["key"], "score:ada")
        answer(delete, {})

        big = self.server.next_json()
        self.assertEqual(big["type"], "kv_set")
        self.server.send(
            {"v": 1, "type": "reply", "id": big["id"], "ok": False, "error": "quota", "message": "full"}
        )

        follow_up = self.server.next_json()
        self.assertEqual(follow_up["type"], "set_profile")
        self.assertEqual(follow_up["about"], "kv-error:quota")

    def test_the_bot_exits_when_stdin_closes(self) -> None:
        self.handshake()
        self.server.process.stdin.close()
        self.assertEqual(self.server.process.wait(timeout=5), 0)

    def test_ping_is_answered_with_pong(self) -> None:
        self.handshake()
        self.server.send({"v": 1, "type": "ping", "t": 12345})

        pong = self.server.next_json()
        self.assertEqual(pong, {"v": 1, "type": "pong", "t": 12345})

    def test_unknown_message_types_are_ignored(self) -> None:
        self.handshake()
        self.server.send({"v": 1, "type": "future_type", "whatever": True})
        self.server.expect_no_line()

        self.server.send({"v": 1, "type": "ping", "t": 7})
        pong = self.server.next_json()
        self.assertEqual(pong["type"], "pong")
        self.assertEqual(pong["t"], 7)

    def test_output_line_past_256_kib_is_refused(self) -> None:
        self.handshake()
        self.server.send(command_event("oversize"))

        follow_up = self.server.next_json()
        self.assertEqual(follow_up["type"], "set_profile")
        self.assertEqual(follow_up["about"], "oversize:line_too_large")
        self.server.expect_no_line()

    def _answer(self, request: dict[str, Any], result: Any) -> None:
        self.server.send(
            {"v": 1, "type": "reply", "id": request["id"], "ok": True, "result": result}
        )

    def test_yapp_poll_and_subscription_requests_use_their_wire_fields(self) -> None:
        self.handshake()
        self.server.send(command_event("yapps"))

        yapp = self.server.next_json()
        self.assertEqual(yapp["type"], "send_yapp")
        self.assertEqual(yapp["space"], "space-1")
        self.assertEqual(yapp["channel"], "channel-1")
        self.assertEqual(yapp["yapp"], "catalog-1")
        self.assertEqual(yapp["title"], "Checklist")
        self._answer(yapp, {"instance": "instance-1"})

        update = self.server.next_json()
        self.assertEqual(update["type"], "update_yapp")
        self.assertEqual(update["instance"], "a" * 64)
        self.assertEqual(update["payload"], {"type": "move", "x": 1})
        self._answer(update, {})

        poll = self.server.next_json()
        self.assertEqual(poll["type"], "send_poll")
        self.assertEqual(poll["options"], ["Pizza", "Salad"])
        self.assertEqual(poll["duration_s"], 60)
        self.assertTrue(poll["multi"])
        self._answer(poll, {"poll": "poll-1", "message_id": "create-1"})

        subscription = self.server.next_json()
        self.assertEqual(subscription["type"], "subscribe")
        self.assertEqual(subscription["channels"], ["c" * 64])
        self.assertEqual(subscription["events"], ["message_created"])
        self._answer(subscription, {"channels": 1, "events": 1})

        follow_up = self.server.next_json()
        self.assertEqual(follow_up["type"], "set_profile")
        self.assertEqual(follow_up["about"], "yapps:instance-1:poll-1:1")

    def test_yapp_sugar_dispatches_on_payload_type(self) -> None:
        self.handshake()
        self.server.send(
            {
                "v": 1,
                "type": "event",
                "event": "yapp_update",
                "space": "space-1",
                "channel": "channel-1",
                "thread": None,
                "instance": "app-1",
                "sender": "b" * 64,
                "payload": {"type": "move", "x": 7},
                "serial": 3,
            }
        )
        reply = self.server.next_json()
        self.assertEqual(reply["type"], "set_profile")
        self.assertEqual(reply["about"], "yapp:7:3")

        self.server.send(
            {
                "v": 1,
                "type": "event",
                "event": "yapp_update",
                "space": "space-1",
                "channel": "channel-1",
                "thread": None,
                "instance": "app-2",
                "sender": "b" * 64,
                "payload": {"type": "other", "x": 9},
                "serial": 1,
            }
        )
        self.server.expect_no_line()

    def test_a_prototype_or_deep_yapp_payload_is_ignored(self) -> None:
        self.handshake()
        for payload in (
            {"type": "move", "x": 5, "__proto__": {"polluted": True}},
            {"type": "move", "x": 6, "nested": {"constructor": {"x": 1}}},
        ):
            self.server.send(
                {
                    "v": 1,
                    "type": "event",
                    "event": "yapp_update",
                    "space": "space-1",
                    "channel": "channel-1",
                    "thread": None,
                    "instance": "app-2",
                    "sender": "b" * 64,
                    "payload": payload,
                    "serial": 1,
                }
            )
        self.server.expect_no_line()

        self.server.send({"v": 1, "type": "ping", "t": 9})
        pong = self.server.next_json()
        self.assertEqual(pong, {"v": 1, "type": "pong", "t": 9})

    def test_poll_closed_reaches_its_handler_with_the_results(self) -> None:
        self.handshake()
        self.server.send(
            {
                "v": 1,
                "type": "event",
                "event": "poll_closed",
                "space": "space-1",
                "channel": "channel-1",
                "thread": None,
                "poll": "poll-1",
                "results": {
                    "question": "Lunch?",
                    "options": [{"text": "Pizza", "count": 4}],
                    "multiple": False,
                    "total_votes": 4,
                    "ended_at_ms": 5,
                },
            }
        )
        reply = self.server.next_json()
        self.assertEqual(reply["type"], "set_profile")
        self.assertEqual(reply["about"], "poll:poll-1:4")

    def answer(self, request: dict[str, Any], result: Any = None) -> None:
        self.server.send(
            {
                "v": 1,
                "type": "reply",
                "id": request["id"],
                "ok": True,
                "result": {} if result is None else result,
            }
        )

    def registration(self) -> list[dict[str, Any]]:
        """Answers a declaration and the profile line that follows, in either order."""
        declarations: list[dict[str, Any]] = []
        profile = False
        for _ in range(4):
            request = self.server.next_json()
            if request["type"] == "declare_host":
                declarations.append(request)
                self.answer(request, {"components": 0, "methods": 0})
                if profile and declarations:
                    return declarations
                continue
            self.assertEqual(request["type"], "set_profile")
            self.answer(request)
            profile = True
            if declarations:
                return declarations
        raise AssertionError("no registration declaration and profile")

    def drain_declarations(self) -> None:
        """Answers any further declaration (registrations may coalesce or follow the profile)."""
        while True:
            try:
                request = self.server.next_json(timeout=0.3)
            except AssertionError:
                return
            self.assertEqual(request["type"], "declare_host")
            self.answer(request, {"components": 0, "methods": 0})

    def test_send_carries_embeds_and_components_and_the_message_edits(self) -> None:
        self.handshake()
        self.server.send(command_event("rich"))

        sent = self.server.next_json()
        self.assertEqual(sent["type"], "send_message")
        self.assertEqual(sent["text"], "cards")
        self.assertEqual(sent["embeds"][0]["title"], "Poll")
        self.assertEqual(sent["embeds"][0]["color"], 3)
        self.assertEqual(sent["embeds"][0]["fields"][0]["inline"], True)
        self.assertEqual(sent["components"][0]["buttons"][0]["custom_id"], "vote:yes")
        self.assertEqual(sent["components"][1]["select"]["options"][1]["value"], "2")
        self.answer(sent, {"message_id": "message-9"})

        edit = self.server.next_json()
        self.assertEqual(edit["type"], "edit_message")
        self.assertEqual(edit["message_id"], "message-9")
        self.assertEqual(edit["text"], "edited")
        self.assertEqual(edit["embeds"][0]["description"], "new card")
        self.assertEqual(edit["components"][0]["buttons"][0]["style"], "danger")
        self.answer(edit)

        follow_up = self.server.next_json()
        self.assertEqual(follow_up["type"], "set_profile")
        self.assertEqual(follow_up["about"], "rich:message-9")

    def test_on_component_declares_and_answers_its_interactions(self) -> None:
        self.handshake()
        self.server.send(command_event("component"))
        declarations = self.registration()
        self.drain_declarations()
        self.assertTrue(declarations)
        self.assertEqual(declarations[-1]["components"], ["vote:", "boom:"])
        self.assertEqual(declarations[-1]["yapp"], [])

        def interaction(custom_id: str, values: list[str] | None = None) -> dict[str, Any]:
            return {
                "v": 1,
                "type": "event",
                "event": "interaction",
                "kind": "component",
                "space": "space-1",
                "channel": "channel-1",
                "thread": None,
                "call_id": "c" * 32,
                "sender": "b" * 64,
                "sender_device": "d" * 64,
                "roles": ["e" * 64],
                "message": "m1",
                "custom_id": custom_id,
                "values": values or [],
            }

        self.server.send(interaction("vote:yes", ["2"]))
        reply = self.server.next_json()
        self.assertEqual(reply["type"], "interaction_reply")
        self.assertEqual(reply["space"], "space-1")
        self.assertEqual(reply["sender"], "b" * 64)
        self.assertEqual(reply["call_id"], "c" * 32)
        self.assertEqual(reply["ephemeral"], {"text": "yes:2"})
        self.answer(reply)

        self.server.send(interaction("vote:ack"))
        ack = self.server.next_json()
        self.assertEqual(ack["type"], "interaction_reply")
        self.assertEqual(ack["ack"], True)
        self.answer(ack)

        self.server.send(interaction("vote:quit"))
        refused = self.server.next_json()
        self.assertEqual(refused["error"], "forbidden")
        self.answer(refused)

        self.server.send(interaction("boom:now"))
        internal = self.server.next_json()
        self.assertEqual(internal["type"], "interaction_reply")
        self.assertEqual(internal["error"], "internal")
        self.answer(internal)
        self.assertNotIn("handler broke", self.server.stderr_text())
        self.assertIn("interaction handler failed: RuntimeError", self.server.stderr_text())

        self.server.send(interaction("nobody:1"))
        unknown = self.server.next_json()
        self.assertEqual(unknown["type"], "interaction_reply")
        self.assertEqual(unknown["error"], "unknown_method")
        self.answer(unknown)

    def test_yapp_handle_declares_and_dispatches_with_dedupe(self) -> None:
        self.handshake()
        self.server.send(command_event("method"))
        declarations = self.registration()
        self.drain_declarations()
        self.assertEqual(len(declarations), 1)
        declaration = declarations[0]
        self.assertEqual(declaration["yapp"][0]["instance"], "a" * 32)
        self.assertEqual(declaration["yapp"][0]["method"], "draw")
        self.assertEqual(declaration["yapp"][0]["roles"], ["c" * 64])
        self.assertEqual(declaration["yapp"][0]["cooldown_ms"], 1000)
        self.assertEqual(
            declaration["yapp"][0]["params"]["properties"]["n"]["type"],
            "integer",
        )

        call = {
            "v": 1,
            "type": "event",
            "event": "interaction",
            "kind": "yapp_call",
            "space": "space-1",
            "channel": "channel-1",
            "thread": None,
            "call_id": "1" * 32,
            "sender": "b" * 64,
            "sender_device": "d" * 64,
            "roles": ["c" * 64],
            "message": "m1",
            "instance": "a" * 32,
            "method": "draw",
            "params": {"n": 7},
        }
        self.server.send(call)
        result = self.server.next_json()
        self.assertEqual(result["type"], "interaction_reply")
        self.assertEqual(result["result"], {"points": 14})
        self.answer(result)

        self.server.send(call)
        duplicate = self.server.next_json()
        self.assertEqual(duplicate["error"], "rate_limited")
        self.answer(duplicate)

    def test_status_reads_the_host_counters(self) -> None:
        self.handshake()
        self.server.send(command_event("status"))
        status = self.server.next_json()
        self.assertEqual(status["type"], "status")
        self.answer(
            status,
            {
                "running": True,
                "interactions": {"received": 5, "delivered": 4},
            },
        )
        follow_up = self.server.next_json()
        self.assertEqual(follow_up["type"], "set_profile")
        self.assertEqual(follow_up["about"], "status:5")


def tick(name: str, tick_id: str, missed: int = 0) -> dict[str, Any]:
    return {
        "v": 1,
        "type": "event",
        "event": "tick",
        "name": name,
        "tick": tick_id,
        "scheduled_at_ms": 1,
        "missed": missed,
    }


class CronTests(unittest.TestCase):
    def setUp(self) -> None:
        self.server = FakeServer(CRON_FIXTURE)
        self.addCleanup(self.server.close)

    def reply(self, request: dict[str, Any], result: Any) -> None:
        self.server.send(
            {"v": 1, "type": "reply", "id": request["id"], "ok": True, "result": result}
        )

    def handshake(self) -> dict[str, Any]:
        self.server.send(
            {"v": 1, "type": "hello", "bot": "crons", "account": "a" * 64, "spaces": []}
        )
        declare = self.server.next_json()
        self.assertEqual(declare["type"], "schedule_declare")
        self.reply(declare, {"declared": 2})
        return declare

    def answer_profile(self, about: str) -> None:
        request = self.server.next_json()
        self.assertEqual(request["type"], "set_profile")
        self.assertEqual(request["about"], about)
        self.reply(request, {})

    def test_declared_crons_are_sent_on_hello(self) -> None:
        declare = self.handshake()
        self.assertEqual(
            declare["jobs"],
            [
                {"name": "count", "every": "5m"},
                {"name": "digest", "cron": "0 9 * * *", "tz": "+03:00", "missed": "once"},
            ],
        )

    def test_a_tick_runs_its_job_and_a_failing_job_is_reported(self) -> None:
        self.handshake()
        self.server.send(tick("count", "7", 2))
        self.answer_profile("count:2")
        done = self.server.next_json()
        self.assertEqual(done["type"], "tick_done")
        self.assertEqual((done["name"], done["tick"], done["ok"]), ("count", "7", True))
        self.assertNotIn("error", done)
        self.reply(done, {"taken": True})

        self.server.send(tick("digest", "8"))
        failed = self.server.next_json()
        self.assertEqual(failed["type"], "tick_done")
        self.assertFalse(failed["ok"])
        self.assertEqual(failed["error"], "RuntimeError")
        self.reply(failed, {"taken": True})

        self.server.send(tick("orphan", "9"))
        self.answer_profile("generic:orphan")
        generic = self.server.next_json()
        self.assertEqual(generic["type"], "tick_done")
        self.assertTrue(generic["ok"])

    def test_cron_schedules_at_runtime_and_remove_cron_removes(self) -> None:
        self.handshake()
        self.server.send(command_event("remind"))
        request = self.server.next_json()
        self.assertEqual(request["type"], "schedule_set")
        self.assertEqual((request["name"], request["every"]), ("reminder:1", "1d"))
        self.reply(request, {"name": "reminder:1", "next_ms": 5})
        self.answer_profile("cron:5")

        self.server.send(command_event("cronlist"))
        listing = self.server.next_json()
        self.assertEqual(listing["type"], "schedule_list")
        self.reply(listing, {"jobs": [{"name": "a"}], "max_jobs": 64})
        self.answer_profile("jobs:1")

        self.server.send(command_event("unremind"))
        removed = self.server.next_json()
        self.assertEqual(removed["type"], "schedule_remove")
        self.reply(removed, {"removed": True})
        self.answer_profile("removed:true")

    def test_ready_and_space_events_reach_their_handlers(self) -> None:
        self.handshake()
        self.server.send(
            {"v": 1, "type": "event", "event": "ready",
             "spaces": [{"id": "s1", "name": "S"}], "syncing": [], "online": True}
        )
        self.answer_profile("ready:1:True")
        self.server.send(
            {"v": 1, "type": "event", "event": "space_joined", "space": "s2", "name": "T"}
        )
        self.answer_profile("joined:s2")
        self.server.send(
            {"v": 1, "type": "event", "event": "space_left", "space": "s1",
             "name": "S", "reason": "banned"}
        )
        self.answer_profile("left:s1:banned")

    def test_stop_runs_its_handlers_then_the_bot_exits(self) -> None:
        self.handshake()
        self.server.send({"v": 1, "type": "event", "event": "stop", "grace_ms": 3000})
        self.answer_profile("bye")
        self.assertEqual(self.server.process.wait(timeout=2.5), 0)


class NoCronTests(unittest.TestCase):
    def test_a_bot_without_crons_declares_only_when_an_earlier_run_did(self) -> None:
        server = FakeServer()
        self.addCleanup(server.close)
        server.send(
            {"v": 1, "type": "hello", "bot": "testbot", "account": "a" * 64,
             "spaces": [], "declared_crons": 1}
        )
        seen = {server.next_json()["type"], server.next_json()["type"]}
        self.assertEqual(seen, {"set_profile", "schedule_declare"})


if __name__ == "__main__":
    unittest.main()
