"""Run the nx-hookd checks with python -m unittest test_nx_hookd."""

import contextlib
import io
import json
import queue
import socket
import socketserver
import tempfile
import threading
import unittest
from pathlib import Path
from typing import cast
from unittest import mock

import nx_hookd

TIMEOUT_SECONDS = 2
NO_SERVER = cast(socketserver.BaseServer, None)


def post(
    path: str,
    headers: dict[str, str],
    body: bytes = b"",
    *,
    end_of_request: bool = True,
) -> str:
    client, served = socket.socketpair()
    with client, served:
        client.settimeout(TIMEOUT_SECONDS)
        served.settimeout(TIMEOUT_SECONDS)
        sent = {"connection": "close", "content-length": str(len(body)), **headers}
        head = [f"POST {path} HTTP/1.1"]
        head += [f"{name}: {value}" for name, value in sent.items()]
        client.sendall("\r\n".join(head).encode() + b"\r\n\r\n" + body)
        if end_of_request:
            client.shutdown(socket.SHUT_WR)
        nx_hookd.Handler(served, "uds", NO_SERVER)
        return client.makefile("rb").readline().decode().strip()


class HookdTests(unittest.TestCase):
    def setUp(self) -> None:
        with contextlib.suppress(queue.Empty):
            while True:
                nx_hookd.jobs.get_nowait()

    def test_a_length_that_is_not_decimal_is_refused_with_400(self) -> None:
        for length in ("-1", "+5", "five"):
            with self.subTest(length=length):
                line = post("/sidepulse/claude", {"content-length": length})
                self.assertRegex(line, r"^HTTP/1\.1 400 ")
                self.assertTrue(nx_hookd.jobs.empty())

    def test_a_body_over_the_cap_is_refused_with_413_before_it_is_read(self) -> None:
        line = post(
            "/sidepulse/claude",
            {"content-length": str(nx_hookd.BODY_CAP_BYTES + 1)},
            end_of_request=False,
        )
        self.assertRegex(line, r"^HTTP/1\.1 413 ")
        self.assertTrue(nx_hookd.jobs.empty())

    def test_a_provider_with_other_characters_is_answered_404(self) -> None:
        line = post("/sidepulse/claude.code", {}, b"{}")
        self.assertRegex(line, r"^HTTP/1\.1 404 ")
        self.assertTrue(nx_hookd.jobs.empty())

    def test_a_body_that_is_not_a_json_object_is_answered_400(self) -> None:
        for body in (b"[1]", b"not json"):
            with self.subTest(body=body):
                line = post("/sidepulse/claude", {}, body)
                self.assertRegex(line, r"^HTTP/1\.1 400 ")
                self.assertTrue(nx_hookd.jobs.empty())

    def test_a_valid_row_is_queued_with_its_forwarded_env_and_answered_204(
        self,
    ) -> None:
        forwarded = json.dumps({"XDG_STATE_HOME": "/state", "COLUMNS": 80})
        body = json.dumps({"hook_event_name": "PreToolUse"}).encode()
        line = post("/sidepulse/claude", {nx_hookd.ENV_HEADER: forwarded}, body)
        self.assertRegex(line, r"^HTTP/1\.1 204 ")
        provider, payload, env = nx_hookd.jobs.get_nowait()
        self.assertEqual(provider, "claude")
        self.assertEqual(payload["hook_event_name"], "PreToolUse")
        self.assertRegex(payload["logged_at"], r"^\d{4}-\d\d-\d\dT\d\d:\d\d:\d\dZ$")
        self.assertEqual(env, {"XDG_STATE_HOME": "/state", "COLUMNS": "80"})
        self.assertTrue(nx_hookd.jobs.empty())

    def test_the_worker_survives_a_payload_that_raises(self) -> None:
        reached_the_next_job = threading.Event()

        def log_sidepulse(provider: str, payload: dict, env: dict[str, str]) -> None:
            if provider == "claude":
                raise RuntimeError("boom")
            reached_the_next_job.set()
            raise SystemExit("end the worker thread before the patch is undone")

        stderr = io.StringIO()
        thread = threading.Thread(target=nx_hookd.worker, daemon=True)
        with (
            mock.patch.object(nx_hookd, "log_sidepulse", log_sidepulse),
            contextlib.redirect_stderr(stderr),
        ):
            thread.start()
            nx_hookd.jobs.put(("claude", {}, {}))
            nx_hookd.jobs.put(("codex", {}, {}))
            survived = reached_the_next_job.wait(TIMEOUT_SECONDS)
            thread.join(TIMEOUT_SECONDS)
        self.assertTrue(survived, stderr.getvalue())
        self.assertFalse(thread.is_alive())
        self.assertIn("sidepulse claude: RuntimeError('boom')", stderr.getvalue())

    def test_reduce_payload_cuts_tool_input_strings_and_drops_nested_values(
        self,
    ) -> None:
        reduced = nx_hookd.reduce_payload(
            {
                "tool_input": {
                    "command": "x" * (nx_hookd.TOOL_INPUT_TEXT_LIMIT + 1),
                    "timeout": 30,
                    "ratio": 0.5,
                    "background": True,
                    "edits": [{"old_string": "a"}],
                    "options": {"all": True},
                    "nothing": None,
                }
            }
        )
        self.assertEqual(
            reduced["tool_input"],
            {
                "command": "x" * nx_hookd.TOOL_INPUT_TEXT_LIMIT,
                "timeout": 30,
                "ratio": 0.5,
                "background": True,
            },
        )

    def test_reduce_payload_keeps_only_a_failed_tool_response_flag(self) -> None:
        failed = nx_hookd.reduce_payload(
            {"tool_response": {"exit_code": 1, "stdout": "long output"}}
        )
        succeeded = nx_hookd.reduce_payload(
            {"tool_response": {"exit_code": 0, "stdout": "long output"}}
        )
        self.assertEqual(failed, {"tool_response": {"success": False}})
        self.assertEqual(succeeded, {})

    def test_rotate_oversized_moves_a_log_past_the_cap_aside(self) -> None:
        with (
            tempfile.TemporaryDirectory() as folder,
            mock.patch.object(nx_hookd, "LOG_CAP_BYTES", 4),
        ):
            log = Path(folder) / "claude.jsonl"
            aside = Path(folder) / "claude.jsonl.1"
            log.write_text("1234")
            nx_hookd.rotate_oversized(log)
            self.assertFalse(aside.exists())
            log.write_text("12345")
            nx_hookd.rotate_oversized(log)
            self.assertFalse(log.exists())
            self.assertEqual(aside.read_text(), "12345")


if __name__ == "__main__":
    unittest.main()
