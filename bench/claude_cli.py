import json
import os
import secrets
import subprocess
import sys
import tempfile
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from typing import Any

JSON = dict[str, Any]
KEY = secrets.token_urlsafe(24)
ISOLATED = ["--tools", "", "--strict-mcp-config", "--setting-sources", "", "--disable-slash-commands",
            "--no-session-persistence"]


def block(part: JSON) -> JSON:
    """Converts a part of a message for Claude.
    @param part JSON - OpenAI text or image
    @return JSON - Claude text or image
    """
    if part["type"] == "text":
        return part
    data = part["image_url"]["url"].removeprefix("data:image/jpeg;base64,")
    return {"type": "image", "source": {"type": "base64", "media_type": "image/jpeg", "data": data}}


def transcript(messages: list[JSON]) -> list[JSON]:
    """Puts a conversation into one message.
    @param messages list[JSON] - the conversation
    @return list[JSON] - the content
    """
    content: list[JSON] = []
    for message in messages:
        parts = message["content"]
        parts = [{"type": "text", "text": parts}] if isinstance(parts, str) else parts
        speaker = "Your earlier reply" if message["role"] == "assistant" else "ScubaDive"
        content += [{"type": "text", "text": f"{speaker}:"}, *map(block, parts)]
    return [*content, {"type": "text", "text": "Write only your next reply."}]


def ask(body: JSON) -> JSON:
    """Asks the signed-in `claude` command.
    @param body JSON - an OpenAI request
    @return JSON - the result event
    """
    system, *messages = body["messages"]
    command = ["claude", "-p", "--model", body["model"], "--input-format", "stream-json", "--output-format",
               "stream-json", "--verbose", *ISOLATED, "--system-prompt", system["content"]]
    if effort := body.get("reasoning_effort"):
        command += ["--effort", effort]
    line = json.dumps({"type": "user", "message": {"role": "user", "content": transcript(messages)}})
    env = {k: v for k, v in os.environ.items() if not k.startswith("CLAUDE")}
    with tempfile.TemporaryDirectory() as empty:
        run = subprocess.run(command, input=line + "\n", capture_output=True, text=True, cwd=empty, env=env, timeout=300)
    events: list[JSON] = [json.loads(e) for e in run.stdout.splitlines() if e.startswith("{")]
    start = next((e for e in events if e.get("subtype") == "init"), {})
    if start.get("tools") != [] or start.get("mcp_servers") != []:
        sys.exit(f"claude is not isolated: {start.get('tools')} {start.get('mcp_servers')} {run.stderr[-500:]}")
    result = next((e for e in events if e["type"] == "result"), {})
    if result.get("is_error", True):
        raise RuntimeError(result.get("result") or run.stderr[-500:] or "no result")
    return result


class Handler(BaseHTTPRequestHandler):
    def do_POST(self) -> None:
        """Answers a chat request."""
        body = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        if not secrets.compare_digest(self.headers.get("Authorization", ""), f"Bearer {KEY}"):
            return self.reply(401, {"error": {"message": "wrong key"}})
        start = time.monotonic()
        try:
            result = ask(body)
        except Exception as e:  # noqa: BLE001
            print("failed:", e, flush=True)
            return self.reply(500, {"error": {"message": str(e)}})
        models = ",".join(result.get("modelUsage", {}))
        print(f"{time.monotonic() - start:.1f} s, {result.get('total_cost_usd', 0):.4f} USD, {models}", flush=True)
        message = {"role": "assistant", "content": result["result"]}
        self.reply(200, {"choices": [{"finish_reason": "stop", "message": message}]})

    def reply(self, code: int, body: JSON) -> None:
        """Sends JSON.
        @param code int - HTTP status
        @param body JSON - the content
        """
        data = json.dumps(body).encode()
        self.send_response(code)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)

    def log_message(self, *_: object) -> None:
        """Keeps the log free of requests.
        @param _ object - not used here
        """


if __name__ == "__main__":
    server = ThreadingHTTPServer(("127.0.0.1", 0), Handler)
    print(server.server_port, KEY, flush=True)
    server.serve_forever()
