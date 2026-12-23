"""Serve Claude Code telemetry hooks from one process instead of one Python start per event."""

import json
import os
import queue
import re
import socketserver
import sys
import threading
from datetime import UTC, datetime
from http.server import BaseHTTPRequestHandler
from pathlib import Path

from sidepulse.audit import default_status_audit_log_path
from sidepulse.collector import _tool_response_looks_failed
from sidepulse.hook import (
    hook_event_socket_disabled,
    routed_hook_payload,
    write_hook_line,
    write_hook_status_audit,
)
from sidepulse.origin import annotate_payload_with_origin
from sidepulse.program_adapter import hook_report
from sidepulse.program_transport import submit_status

ENV_HEADER = "x-hook-env"
LOG_CAP_BYTES = 256 * 1024 * 1024
BODY_CAP_BYTES = 32 * 1024 * 1024
PROVIDER = re.compile(r"[a-z0-9_-]+")
TOOL_INPUT_TEXT_LIMIT = 200


def socket_path() -> Path:
    return Path(
        os.environ.get("NX_HOOKD_SOCKET") or Path.home() / ".local/state/nx/hookd.sock"
    )


def sidepulse_log_path(provider: str, env: dict[str, str]) -> Path:
    forwarded = Path(env.get("XDG_STATE_HOME") or "")
    state = forwarded if forwarded.is_absolute() else Path.home() / ".local/state"
    return state / "sidepulse" / "agent-monitor" / f"{provider}.jsonl"


def reduce_payload(payload: dict) -> dict:
    payload = dict(payload)
    if _tool_response_looks_failed(payload.pop("tool_response", None)):
        payload["tool_response"] = {"success": False}
    tool_input = payload.get("tool_input")
    if isinstance(tool_input, dict):
        payload["tool_input"] = {
            key: value[:TOOL_INPUT_TEXT_LIMIT] if isinstance(value, str) else value
            for key, value in tool_input.items()
            if isinstance(value, str | int | float | bool)
        }
    return payload


def rotate_oversized(path: Path) -> None:
    try:
        if path.stat().st_size > LOG_CAP_BYTES:
            os.replace(path, path.with_name(f"{path.name}.1"))
    except FileNotFoundError:
        pass


def log_sidepulse(provider: str, payload: dict, env: dict[str, str]) -> None:
    payload = annotate_payload_with_origin(provider, reduce_payload(payload), env=env)
    actual_provider, log_path, line = routed_hook_payload(
        provider,
        sidepulse_log_path(provider, env),
        json.dumps(payload, ensure_ascii=False),
    )
    for step in (
        lambda: rotate_oversized(log_path),
        lambda: write_hook_line(log_path, line),
        lambda: rotate_oversized(default_status_audit_log_path()),
        lambda: write_hook_status_audit(actual_provider, line),
        lambda: report_status(actual_provider, line),
    ):
        try:
            step()
        except Exception as exc:  # noqa: BLE001
            print(f"sidepulse {provider}: {exc!r}", file=sys.stderr, flush=True)


def report_status(provider: str, line: dict) -> None:
    if hook_event_socket_disabled():
        return
    report = hook_report(provider, line)
    if report is not None:
        submit_status(report, timeout=0.2)


jobs: queue.Queue = queue.Queue()


def worker() -> None:
    while True:
        provider, payload, env = jobs.get()
        try:
            log_sidepulse(provider, payload, env)
        except Exception as exc:  # noqa: BLE001
            print(f"sidepulse {provider}: {exc!r}", file=sys.stderr, flush=True)


class Handler(BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"

    def do_POST(self) -> None:
        parts = self.path.strip("/").split("/")
        length = self.headers.get("content-length") or "0"
        if not length.isascii() or not length.isdecimal():
            self.refuse(400)
            return
        if int(length) > BODY_CAP_BYTES:
            self.refuse(413)
            return
        body = self.rfile.read(int(length))
        is_sidepulse = len(parts) == 2 and parts[0] == "sidepulse"
        if not is_sidepulse or not PROVIDER.fullmatch(parts[1]):
            self.reply(404)
            return
        try:
            payload = json.loads(body or b"{}")
            env = json.loads(self.headers.get(ENV_HEADER) or "{}")
        except json.JSONDecodeError:
            self.reply(400)
            return
        if not isinstance(payload, dict) or not isinstance(env, dict):
            self.reply(400)
            return
        payload.setdefault(
            "logged_at", datetime.now(UTC).strftime("%Y-%m-%dT%H:%M:%SZ")
        )
        jobs.put((parts[1], payload, {str(k): str(v) for k, v in env.items()}))
        self.reply(204)

    def reply(self, status: int) -> None:
        self.send_response(status)
        self.send_header("content-length", "0")
        self.end_headers()

    def refuse(self, status: int) -> None:
        self.close_connection = True
        self.reply(status)

    def address_string(self) -> str:
        return "uds"

    def log_message(self, format: str, *args) -> None:
        pass


class Server(socketserver.ThreadingMixIn, socketserver.UnixStreamServer):
    daemon_threads = True


def main() -> None:
    path = socket_path()
    path.parent.mkdir(parents=True, exist_ok=True)
    path.unlink(missing_ok=True)
    threading.Thread(target=worker, daemon=True).start()
    os.umask(0o077)
    with Server(str(path), Handler) as server:
        server.serve_forever()


if __name__ == "__main__":
    main()
