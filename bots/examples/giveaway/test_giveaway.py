from __future__ import annotations

import json
import os
import subprocess
import sys
import threading
import time
import unittest
from pathlib import Path
from typing import Any, Callable

ROOT = Path(__file__).resolve().parent
SCRIPT = ROOT / "giveaway.py"

BOT = "0" * 64
ALICE = "a" * 64
BOB = "b" * 64
CARA = "c" * 64


class FakeServer:
    def __init__(
        self,
        kv: dict[str, Any] | None = None,
        members: list[dict[str, str]] | None = None,
    ) -> None:
        self.kv = kv if kv is not None else {}
        self.members = members or []
        self.message_seq = 1
        self.pending: list[dict[str, Any]] = []
        self.failures: list[
            tuple[str, str, Callable[[dict[str, Any]], bool]]
        ] = []
        self.condition = threading.Condition()
        self.stderr: list[bytes] = []
        self.closed = False
        self.process = subprocess.Popen(
            [sys.executable, "-I", str(SCRIPT)],
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            cwd=str(ROOT),
            env={
                **os.environ,
                "GIVEAWAY_RETRY_MS": "5",
            },
        )
        threading.Thread(target=self._read_stdout, daemon=True).start()
        threading.Thread(target=self._read_stderr, daemon=True).start()

    def _read_stdout(self) -> None:
        assert self.process.stdout is not None
        while True:
            line = self.process.stdout.readline()
            if not line:
                break
            try:
                request = json.loads(line.decode("utf-8"))
            except (UnicodeDecodeError, json.JSONDecodeError):
                continue
            if isinstance(request, dict) and request.get("type") != "pong":
                self._handle(request)

    def _read_stderr(self) -> None:
        assert self.process.stderr is not None
        while True:
            chunk = self.process.stderr.readline()
            if not chunk:
                break
            self.stderr.append(chunk)

    def stderr_text(self) -> str:
        return b"".join(self.stderr).decode("utf-8", "replace")

    def send(self, message: dict[str, Any]) -> None:
        if self.closed or self.process.stdin is None:
            return
        line = json.dumps(message, ensure_ascii=False, separators=(",", ":")).encode(
            "utf-8"
        )
        try:
            self.process.stdin.write(line + b"\n")
            self.process.stdin.flush()
        except OSError:
            pass

    def reply(self, request: dict[str, Any], result: Any = None) -> None:
        self.send(
            {
                "v": 1,
                "type": "reply",
                "id": request["id"],
                "ok": True,
                "result": {} if result is None else result,
            }
        )

    def fail(self, request: dict[str, Any], code: str) -> None:
        self.send(
            {
                "v": 1,
                "type": "reply",
                "id": request["id"],
                "ok": False,
                "error": code,
                "message": code,
            }
        )

    def fail_once(
        self,
        type_name: str,
        code: str,
        predicate: Callable[[dict[str, Any]], bool] = lambda _request: True,
    ) -> None:
        self.failures.append((type_name, code, predicate))

    def _handle(self, request: dict[str, Any]) -> None:
        with self.condition:
            for index, (type_name, code, predicate) in enumerate(self.failures):
                if request.get("type") == type_name and predicate(request):
                    self.failures.pop(index)
                    self.fail(request, code)
                    self.pending.append(request)
                    self.condition.notify_all()
                    return

            self._default_reply(request)
            self.pending.append(request)
            self.condition.notify_all()

    def _default_reply(self, request: dict[str, Any]) -> None:
        type_name = request.get("type")
        if type_name in {"register_commands", "react", "edit_message", "delete_message"}:
            self.reply(request)
        elif type_name == "send_message":
            self.reply(request, {"message_id": f"msg-{self.message_seq}"})
            self.message_seq += 1
        elif type_name == "list_members":
            self.reply(request, {"members": self.members, "next": None})
        elif type_name == "kv_get":
            self.reply(
                request,
                {"value": self.kv.get(request.get("key"))},
            )
        elif type_name == "kv_set":
            self.kv[request["key"]] = json.loads(
                json.dumps(request.get("value"), ensure_ascii=False)
            )
            self.reply(request)
        elif type_name == "kv_delete":
            self.kv.pop(request.get("key"), None)
            self.reply(request)
        else:
            self.reply(request)

    def next(
        self,
        type_name: str,
        predicate: Callable[[dict[str, Any]], bool] = lambda _request: True,
        timeout: float = 5.0,
    ) -> dict[str, Any]:
        deadline = time.monotonic() + timeout
        with self.condition:
            while True:
                for index, request in enumerate(self.pending):
                    if request.get("type") == type_name and predicate(request):
                        return self.pending.pop(index)
                remaining = deadline - time.monotonic()
                if remaining <= 0:
                    raise AssertionError(
                        f"timed out waiting for {type_name}; stderr:\n"
                        f"{self.stderr_text()}\npending: "
                        f"{[request.get('type') for request in self.pending]}"
                    )
                self.condition.wait(remaining)

    def expect_none(
        self,
        type_name: str,
        predicate: Callable[[dict[str, Any]], bool] = lambda _request: True,
        timeout: float = 0.25,
    ) -> None:
        deadline = time.monotonic() + timeout
        with self.condition:
            while True:
                for request in self.pending:
                    if request.get("type") == type_name and predicate(request):
                        raise AssertionError(
                            f"unexpected {type_name}: {request}"
                        )
                remaining = deadline - time.monotonic()
                if remaining <= 0:
                    return
                self.condition.wait(remaining)

    def close(self) -> None:
        if self.closed:
            return
        self.closed = True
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


def message(message_id: str, author: str) -> dict[str, Any]:
    return {
        "id": message_id,
        "author": {
            "account": author,
            "name": "Ada" if author == ALICE else "Member",
            "bot": False,
        },
        "text": "/giveaway",
        "reply_to": None,
        "attachments": [],
        "created_at_ms": 0,
    }


def command(
    action: str,
    options: dict[str, Any] | None = None,
    invoker: str = ALICE,
    message_id: str = "cmd-1",
) -> dict[str, Any]:
    return {
        "v": 1,
        "type": "event",
        "event": "command",
        "space": "space-1",
        "channel": "channel-1",
        "thread": None,
        "name": "giveaway",
        "args": "",
        "options": {"action": action, **(options or {})},
        "invoker": {
            "account": invoker,
            "name": "Ada" if invoker == ALICE else "Member",
        },
        "message": message(message_id, invoker),
    }


def reaction(
    event: str, message_id: str, account: str, emoji: str = "🎉"
) -> dict[str, Any]:
    return {
        "v": 1,
        "type": "event",
        "event": event,
        "space": "space-1",
        "channel": "channel-1",
        "thread": None,
        "message_id": message_id,
        "emoji": emoji,
        "account": account,
    }


class GiveawayTests(unittest.TestCase):
    def setUp(self) -> None:
        self.server = FakeServer()
        self.addCleanup(self.server.close)

    def handshake(self) -> None:
        self.server.send(
            {
                "v": 1,
                "type": "hello",
                "bot": "giveaway",
                "account": BOT,
                "spaces": [{"id": "space-1", "name": "Test Space"}],
            }
        )
        self.server.next("register_commands")
        self.server.next(
            "kv_get", lambda request: request["key"] == "giveaway:index"
        )
        self.server.next(
            "kv_set", lambda request: request["key"] == "giveaway:index"
        )

    def start(
        self, duration: str = "10m", winners: int = 1
    ) -> tuple[str, str]:
        self.server.send(
            command(
                "start",
                {"prize": "Movie night", "duration": duration, "winners": winners},
                message_id="cmd-start",
            )
        )
        announcement = self.server.next(
            "send_message", lambda request: not request.get("ephemeral")
        )
        self.assertIn("Movie night", announcement["text"])
        self.assertIn("React with 🎉", announcement["text"])

        giveaway_id = announcement["text"].split("ID: ", 1)[1].splitlines()[0]
        self.server.next(
            "react", lambda request: request.get("emoji") == "🎉"
        )
        self.server.next(
            "kv_set",
            lambda request: request["key"] == f"giveaway:{giveaway_id}",
        )
        self.server.next(
            "kv_set",
            lambda request: request["key"] == "giveaway:index"
            and any(
                item.get("id") == giveaway_id
                for item in request["value"]["items"]
            ),
        )
        self.server.next(
            "send_message", lambda request: request.get("ephemeral") is True
        )
        return giveaway_id, f"msg-{self.server.message_seq - 2}"

    def enter(self, giveaway_id: str, message_id: str, account: str) -> None:
        self.server.send(reaction("reaction_added", message_id, account))
        self.server.next(
            "kv_set",
            lambda request: request["key"].startswith(
                f"giveaway:{giveaway_id}:entrants:"
            )
            and account in request["value"],
        )
        self.server.next(
            "kv_set",
            lambda request: request["key"] == "giveaway:index"
            and any(
                item.get("id") == giveaway_id and item.get("entries", 0) > 0
                for item in request["value"]["items"]
            ),
        )

    def end(self, giveaway_id: str) -> dict[str, Any]:
        self.server.send(
            command("end", {"id": giveaway_id}, message_id="cmd-end")
        )
        result = self.server.next(
            "send_message",
            lambda request: request.get("reply_to")
            and not request.get("ephemeral"),
        )
        self.server.next(
            "edit_message",
            lambda request: "ended" in request.get("text", ""),
        )
        self.server.next(
            "kv_set",
            lambda request: request["key"] == f"giveaway:{giveaway_id}"
            and request["value"].get("status") == "ended",
        )
        return result

    def test_start_posts_announcement_reacts_stores_state_and_confirms(self) -> None:
        self.handshake()
        giveaway_id, _message_id = self.start()
        state = self.server.kv[f"giveaway:{giveaway_id}"]
        self.assertEqual(state["status"], "active")
        self.assertEqual(state["creator"], ALICE)
        self.assertEqual(state["prize"], "Movie night")

    def test_reactions_add_and_remove_unique_entrants(self) -> None:
        self.handshake()
        giveaway_id, message_id = self.start()

        self.enter(giveaway_id, message_id, BOB)
        self.assertEqual(
            self.server.kv[f"giveaway:{giveaway_id}:entrants:0"], [BOB]
        )

        self.server.send(reaction("reaction_added", message_id, BOB))
        self.server.expect_none(
            "kv_set",
            lambda request: request["key"].startswith(
                f"giveaway:{giveaway_id}:entrants:"
            ),
        )

        self.server.send(reaction("reaction_removed", message_id, BOB))
        self.server.next(
            "kv_set",
            lambda request: request["key"]
            == f"giveaway:{giveaway_id}:entrants:0"
            and request["value"] == [],
        )
        self.server.next(
            "kv_set",
            lambda request: request["key"] == f"giveaway:{giveaway_id}"
            and request["value"].get("entrant_count") == 0,
        )

    def test_ending_replies_with_mentions_and_edits_announcement(self) -> None:
        self.server.close()
        self.server = FakeServer(
            members=[
                {"account": BOB, "name": "Bob"},
                {"account": CARA, "name": "Cara"},
            ]
        )
        self.addCleanup(self.server.close)
        self.handshake()
        giveaway_id, message_id = self.start()
        self.enter(giveaway_id, message_id, BOB)
        self.enter(giveaway_id, message_id, CARA)

        result = self.end(giveaway_id)
        self.assertIn("Winner", result["text"])
        self.assertIn("Entries: 2", result["text"])
        self.assertRegex(result["text"], r"@(Bob|Cara)")

        state = self.server.kv[f"giveaway:{giveaway_id}"]
        self.assertEqual(state["status"], "ended")
        self.assertEqual(len(state["winners_list"]), 1)

    def test_reroll_picks_a_new_winner(self) -> None:
        self.server.close()
        self.server = FakeServer(
            members=[
                {"account": BOB, "name": "Bob"},
                {"account": CARA, "name": "Cara"},
            ]
        )
        self.addCleanup(self.server.close)
        self.handshake()
        giveaway_id, message_id = self.start()
        self.enter(giveaway_id, message_id, BOB)
        self.enter(giveaway_id, message_id, CARA)
        self.end(giveaway_id)

        before = self.server.kv[f"giveaway:{giveaway_id}"]["winners_list"][0]
        self.server.send(
            command("reroll", {"id": giveaway_id}, message_id="cmd-reroll")
        )
        result = self.server.next(
            "send_message",
            lambda request: request.get("reply_to")
            and "rerolled" in request["text"],
        )
        self.server.next(
            "kv_set",
            lambda request: request["key"] == f"giveaway:{giveaway_id}"
            and request["value"].get("winners_list")
            and request["value"]["winners_list"][0] != before,
        )
        self.assertIn(f"@{'Cara' if before == BOB else 'Bob'}", result["text"])

    def test_restart_resumes_timer_and_entrants_from_kv(self) -> None:
        first = FakeServer(
            members=[
                {"account": BOB, "name": "Bob"},
                {"account": CARA, "name": "Cara"},
            ]
        )
        self.addCleanup(first.close)
        self.server = first
        self.handshake()
        giveaway_id, message_id = self.start(duration="2s")
        self.enter(giveaway_id, message_id, BOB)
        first.close()

        second = FakeServer(kv=dict(first.kv), members=first.members)
        self.addCleanup(second.close)
        self.server = second
        self.handshake()
        page = second.next(
            "kv_get",
            lambda request: request["key"].startswith(
                f"giveaway:{giveaway_id}:entrants:"
            ),
        )
        self.assertEqual(page["key"], f"giveaway:{giveaway_id}:entrants:0")

        result = second.next(
            "send_message",
            lambda request: request.get("reply_to")
            and not request.get("ephemeral"),
            timeout=5,
        )
        self.assertIn("Bob", result["text"])
        second.next(
            "kv_set",
            lambda request: request["key"] == f"giveaway:{giveaway_id}"
            and request["value"].get("status") == "ended",
        )

    def test_near_full_kv_index_refuses_a_new_giveaway(self) -> None:
        self.server.close()
        self.server = FakeServer(
            kv={
                "giveaway:index": {
                    "v": 1,
                    "items": [
                        {
                            "id": "old",
                            "space": "space-1",
                            "status": "ended",
                            "entries": 0,
                            "pages": 0,
                            "bytes": 900 * 1024,
                            "ended_at_ms": 1,
                        }
                    ],
                    "total_bytes": 900 * 1024,
                }
            }
        )
        self.addCleanup(self.server.close)
        self.handshake()

        self.server.send(
            command("start", {"prize": "Pizza", "duration": "10m", "winners": 1})
        )
        reply = self.server.next(
            "send_message", lambda request: request.get("ephemeral") is True
        )
        self.assertIn("storage is almost full", reply["text"])
        self.server.expect_none(
            "send_message", lambda request: not request.get("ephemeral")
        )

    def test_quota_error_is_an_ephemeral_reply(self) -> None:
        self.handshake()
        self.server.fail_once(
            "kv_set",
            "quota",
            lambda request: request["key"].startswith("giveaway:"),
        )

        self.server.send(
            command("start", {"prize": "Pizza", "duration": "10m", "winners": 1})
        )
        self.server.next(
            "send_message", lambda request: not request.get("ephemeral")
        )
        reply = self.server.next(
            "send_message",
            lambda request: request.get("ephemeral") is True
            and "quota is full" in request["text"],
        )
        self.assertIn("quota is full", reply["text"])

    def test_only_the_creator_can_end(self) -> None:
        self.handshake()
        giveaway_id, _message_id = self.start()

        self.server.send(
            command("end", {"id": giveaway_id}, BOB, "cmd-end-other")
        )
        reply = self.server.next(
            "send_message", lambda request: request.get("ephemeral") is True
        )
        self.assertIn("Only the member who started", reply["text"])
        self.server.expect_none("list_members")

    def test_rate_limited_announcement_is_retried(self) -> None:
        self.handshake()
        self.server.fail_once(
            "send_message", "rate_limited", lambda request: not request.get("ephemeral")
        )

        self.server.send(
            command("start", {"prize": "Movie night", "duration": "10m", "winners": 1})
        )
        first = self.server.next(
            "send_message", lambda request: not request.get("ephemeral")
        )
        second = self.server.next(
            "send_message", lambda request: not request.get("ephemeral")
        )
        self.assertEqual(first["text"], second["text"])


if __name__ == "__main__":
    unittest.main()
