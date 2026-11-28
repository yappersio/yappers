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


class FakeServer:
    def __init__(self) -> None:
        self.process = subprocess.Popen(
            [sys.executable, "-I", str(FIXTURE)],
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


if __name__ == "__main__":
    unittest.main()
