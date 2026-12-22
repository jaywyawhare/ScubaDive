import json
import re
from http.server import BaseHTTPRequestHandler, HTTPServer
from typing import Any

JSON = dict[str, Any]
STEPS: list[list[tuple[str, str | JSON]]] = [
    [("click_element", "Press me")],
    [("click", "Press me")],
    [("click_element", "Your name"), ("type_text", {"text": "Zoë 42"})],
    [("press_keys", {"keys": k}) for k in ("enter", "ctrl+a", "ctrl+x")],
    [("click_element", "Password"), ("type_text", {"text": "secret"})],
    [("finish", {"success": True, "summary": "The plan is complete."})],
]
turn = 0


def call(name: str, what: str | JSON, caption: str) -> JSON:
    """Builds one call of the plan.
    @param name str - tool name
    @param what str | JSON - label of a control, or the arguments
    @param caption str - the list of controls
    @return JSON - the call
    """
    if isinstance(what, str):
        found = re.search(rf'^(\d+): [^"\n]*"{what}" at \((\d+), (\d+)\)', caption, re.M)
        if not found:
            print("MODEL could not find", what, "in:\n" + caption, flush=True)
            return {"name": "finish", "input": {"success": False, "summary": f"no {what}"}}
        number, x, y = map(int, found.groups())
        place = {"id": number} if name == "click_element" else {"x": x, "y": y}
        what = {**place, "button": "left", "count": 1}
    return {"name": name, "input": {**what, "why": "Test", "consequential": False}}


class Model(BaseHTTPRequestHandler):
    def do_POST(self) -> None:
        """Answers with the next step of the plan."""
        global turn
        body = json.loads(self.rfile.read(int(self.headers["content-length"])))
        content = body["messages"][-1]["content"]
        texts = [c["text"] for c in content if c["type"] == "text"]
        images = sum(c["type"] == "image_url" for c in content)
        for line in re.findall(r"Result of call.*", texts[0]):
            print("MODEL got", line, flush=True)
        print("MODEL turn", turn, "images", images, flush=True)
        caption = "\n".join(texts)
        calls = [call(n, w, caption) for n, w in STEPS[turn]]
        turn += 1
        message = {"role": "assistant", "content": json.dumps({"calls": calls})}
        reply = json.dumps({"choices": [{"finish_reason": "stop", "message": message}]}).encode()
        self.send_response(200)
        self.send_header("content-length", str(len(reply)))
        self.end_headers()
        self.wfile.write(reply)

    def log_message(self, *_: object) -> None:
        """Keeps the log free of requests.
        @param _ object - not used here
        """


HTTPServer(("127.0.0.1", 8765), Model).serve_forever()
