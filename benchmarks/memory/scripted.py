"""A model that costs nothing: it says what a script says.

It speaks the Chat Completions protocol of OpenAI and the Messages protocol of
Anthropic, so that different programs can be given the same work. Streamed, the
latter is for jcode; whole, it is for Octopus and has sealed thinking in it.
What it answers follows from the request alone, never from a counter that
agents at work together would share.

An agent reads one file per turn, then waits: the model does not answer until
`release` is called. While it waits every agent is in the middle of its
work, with all it has read, and can be measured.
"""

from __future__ import annotations

import json
import re
import threading
import time
import uuid
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from typing import Any, Callable

# In the task of an agent: how many files it is to read before it waits.
TASK = "Read the files, {turns} turns."
_TURNS = re.compile(r"Read the files, (\d+) turns\.")
# In the goal of an orchestrator: how many workers, and their turns.
GOAL = "Plan {workers} workers, each {turns} turns."
_GOAL = re.compile(r"Plan (\d+) workers, each (\d+) turns\.")


def _said(messages: list[dict[str, Any]], role: str) -> list[dict[str, Any]]:
    return [m for m in messages if m["role"] == role]


def answer(messages: list[dict[str, Any]], tools: set[str]) -> tuple[str, Any]:
    """`("tool", (name, arguments))`, `("wait", ...)` or `("text", words)`."""
    users = [json.dumps(m["content"]) for m in _said(messages, "user")]
    goal = next((m for u in users if (m := _GOAL.search(u))), None)
    if goal and "plan_work" in tools:
        if any("plan_work" in json.dumps(m) for m in _said(messages, "assistant")):
            return "text", "The work is under way."
        items = [
            {"title": f"Part {i}", "objective": TASK.format(turns=goal[2]), "checks": [], "touches": [f"part{i}.txt"]}
            for i in range(int(goal[1]))
        ]
        return "tool", ("plan_work", {"items": items})
    task = next((m for u in reversed(users) if (m := _TURNS.search(u))), None)
    if task is None:  # A title or a summary somebody asks for on the side.
        return "text", "Fixture"
    turns = int(task[1])
    done = len(_said(messages, "assistant"))
    if done < turns:
        name = "read_file" if "read_file" in tools else "read"
        key = "path" if name == "read_file" else "file_path"
        return "tool", (name, {key: f"part{done % 40}.txt"})
    return "wait", None


class Model:
    """The server. `waiting` agents are held until `release`."""

    def __init__(self) -> None:
        self._go = threading.Event()
        self._lock = threading.Condition()
        self._waiting = 0
        self.requests = 0
        self.largest = 0
        model = self

        class Handler(BaseHTTPRequestHandler):
            protocol_version = "HTTP/1.1"

            def do_GET(self) -> None:
                self._send(b'{"data": [{"id": "scripted"}]}', "application/json")

            def do_POST(self) -> None:
                body = self.rfile.read(int(self.headers.get("Content-Length", 0)))
                request = json.loads(body)
                model.saw(len(body))
                anthropic = "/messages" in self.path
                tools = {t["name"] if anthropic else t["function"]["name"] for t in request.get("tools", [])}
                del body
                kind, what = answer(request["messages"], tools)
                name, streamed = request["model"], request.get("stream", False)
                del request
                if kind == "wait":
                    model.hold()
                    kind, what = ("tool", ("finish", {"summary": "done"})) if "finish" in tools else ("text", "done")
                if anthropic and not streamed:
                    self._send(json.dumps(message(name, kind, what)).encode(), "application/json")
                elif anthropic:
                    self._send(messages_stream(name, kind, what), "text/event-stream")
                else:
                    self._send(json.dumps(chat(name, kind, what)).encode(), "application/json")

            def _send(self, data: bytes, kind: str) -> None:
                try:
                    self.send_response(200)
                    self.send_header("Content-Type", kind)
                    self.send_header("Content-Length", str(len(data)))
                    self.end_headers()
                    self.wfile.write(data)
                except (BrokenPipeError, ConnectionResetError):
                    pass

            def log_message(self, *args: Any) -> None:
                pass

        class Server(ThreadingHTTPServer):
            daemon_threads = True
            request_queue_size = 128

        self._server = Server(("127.0.0.1", 0), Handler)
        self.url = f"http://127.0.0.1:{self._server.server_port}"
        threading.Thread(target=self._server.serve_forever, daemon=True).start()

    def saw(self, size: int) -> None:
        with self._lock:
            self.requests += 1
            self.largest = max(self.largest, size)

    def hold(self) -> None:
        with self._lock:
            self._waiting += 1
            self._lock.notify_all()
        self._go.wait()
        with self._lock:
            self._waiting -= 1

    def wait_for(self, agents: int, timeout: float, over: Callable[[], bool] = lambda: False) -> None:
        """Until so many wait. Gives up at once when `over` says that they
        have ended without getting there."""
        end = time.monotonic() + timeout
        while time.monotonic() < end:
            with self._lock:
                if self._lock.wait_for(lambda: self._waiting >= agents, 1):
                    return
            if over():
                break
        raise TimeoutError(f"{self._waiting} of {agents} agents got to their last turn")

    def release(self) -> None:
        self._go.set()

    def close(self) -> None:
        self.release()
        self._server.shutdown()


def chat(model: str, kind: str, what: Any) -> dict[str, Any]:
    message: dict[str, Any] = {"role": "assistant", "content": what if kind == "text" else None}
    if kind == "tool":
        name, args = what
        message["tool_calls"] = [
            {"id": "call_" + uuid.uuid4().hex, "type": "function", "function": {"name": name, "arguments": json.dumps(args)}}
        ]
    return {
        "id": "chat_" + uuid.uuid4().hex,
        "model": model,
        "choices": [{"index": 0, "message": message, "finish_reason": "tool_calls" if kind == "tool" else "stop"}],
        "usage": {"prompt_tokens": 100, "completion_tokens": 20},
    }


# Sealed, 600 tokens of thinking are about so many characters.
THOUGHT = 3200


def message(model: str, kind: str, what: Any) -> dict[str, Any]:
    said = (
        {"type": "tool_use", "id": "toolu_" + uuid.uuid4().hex, "name": what[0], "input": what[1]}
        if kind == "tool" else {"type": "text", "text": what}
    )
    seal = (uuid.uuid4().hex * (THOUGHT // 32 + 1))[:THOUGHT]
    return {
        "id": "msg_" + uuid.uuid4().hex, "type": "message", "role": "assistant", "model": model,
        "content": [{"type": "thinking", "thinking": "", "signature": seal}, said],
        "stop_reason": "tool_use" if kind == "tool" else "end_turn",
        "usage": {"input_tokens": 100, "output_tokens": 620},
    }


def messages_stream(model: str, kind: str, what: Any) -> bytes:
    tool = kind == "tool"
    if tool:
        start = {"type": "tool_use", "id": "toolu_" + uuid.uuid4().hex, "name": what[0], "input": {}}
        delta = {"type": "input_json_delta", "partial_json": json.dumps(what[1])}
    else:
        start = {"type": "text", "text": ""}
        delta = {"type": "text_delta", "text": what}
    events = [
        ("message_start", {"message": {"type": "message", "id": "msg_" + uuid.uuid4().hex, "role": "assistant", "model": model,
                                       "content": [], "usage": {"input_tokens": 100, "output_tokens": 1}}}),
        ("content_block_start", {"index": 0, "content_block": start}),
        ("content_block_delta", {"index": 0, "delta": delta}),
        ("content_block_stop", {"index": 0}),
        ("message_delta", {"delta": {"stop_reason": "tool_use" if tool else "end_turn"}, "usage": {"output_tokens": 20}}),
        ("message_stop", {}),
    ]
    return "".join(f"event: {k}\ndata: {json.dumps({'type': k, **d})}\n\n" for k, d in events).encode()
