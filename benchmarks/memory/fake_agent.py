"""An agent that speaks ACP and answers every message with long text.

`measure.py` puts it on the PATH as `opencode`, so that chats can be measured
without an account. What it needs itself is told apart from ours.
"""

import json
import sys

PIECE = "All work and no play makes for a dull conversation about files. " * 16  # 1 KB


def write(message: dict) -> None:
    sys.stdout.write(json.dumps({"jsonrpc": "2.0", **message}) + "\n")
    sys.stdout.flush()


def update(session: str, what: dict) -> None:
    write({"method": "session/update", "params": {"sessionId": session, "update": what}})


def turn(session: str, kilobytes: int) -> None:
    """One tool call for every 8 KB said, as agents that read files do."""
    for i in range(0, kilobytes, 8):
        call = f"call_{i}"
        update(session, {"sessionUpdate": "tool_call", "toolCallId": call, "title": f"Read part{i}.txt",
                         "kind": "read", "status": "in_progress"})
        update(session, {"sessionUpdate": "tool_call_update", "toolCallId": call, "status": "completed",
                         "content": [{"type": "content", "content": {"type": "text", "text": PIECE * 4}}]})
        for _ in range(4):
            update(session, {"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": PIECE}})


def main() -> None:
    for line in sys.stdin:
        m = json.loads(line)
        p = m.get("params") or {}
        method = m.get("method")
        if method == "initialize":
            result = {"protocolVersion": 1, "agentCapabilities": {"loadSession": True}}
        elif method == "session/new":
            result = {"sessionId": "ses_1"}
        elif method == "session/prompt":
            turn(p["sessionId"], int(p["prompt"][0]["text"].split()[1]))
            result = {"stopReason": "end_turn"}
        elif "id" in m and method:
            result = {}
        else:
            continue
        write({"id": m["id"], "result": result})


if __name__ == "__main__":
    main()
