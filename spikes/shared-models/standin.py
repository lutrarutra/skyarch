"""A stand-in for a model service: speaks Anthropic Messages, OpenAI Responses, OpenAI Chat Completions and
Gemini's generateContent. It answers a first request with one call of the tool `observe`, one that has the
tool's answer with a fixed text, and notes who asked for what. Draft, for the test in run.py."""
import http.server, json, ssl, threading, time

TEXT = "Stand-in answer."
RESULT = "stand-in desktop"  # what the tool of mcp.py answers


def names(tools):
    out = []
    for t in tools or []:
        if t.get("type") == "namespace" or "functionDeclarations" in t:
            for x in t.get("tools") or t.get("functionDeclarations"):
                out.append((t.get("name"), x["name"]))
        elif "function" in t:
            out.append((None, t["function"]["name"]))
        else:
            out.append((None, t.get("name") or t.get("type")))
    return out


class Handler(http.server.BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"

    def log_message(self, *a):
        pass

    def note(self, **more):
        h = self.headers
        self.server.seen.append(dict(
            method=self.command, path=self.path,
            key=h.get("x-api-key") or h.get("x-goog-api-key") or (h.get("authorization") or "").removeprefix("Bearer ") or None,
            agent=h.get("user-agent"), headers=sorted(k.lower() for k in h), **more))

    def plain(self, code, body):
        body = json.dumps(body).encode()
        self.send_response(code)
        self.send_header("content-type", "application/json")
        self.send_header("content-length", str(len(body)))
        self.end_headers()
        if self.command != "HEAD":
            self.wfile.write(body)

    def do_HEAD(self):
        self.note(); self.plain(200, {})

    def do_GET(self):
        self.note()
        if self.path.split("?")[0].endswith("/models"):
            if "v1beta" in self.path:
                return self.plain(200, {"models": [{"name": "models/" + m, "displayName": m, "inputTokenLimit": 100000,
                    "outputTokenLimit": 8000, "supportedGenerationMethods": ["generateContent"]} for m in self.server.models]})
            return self.plain(200, {"object": "list", "has_more": False, "data": [
                {"id": m, "type": "model", "object": "model", "display_name": m, "created_at": "2026-01-01T00:00:00Z",
                 "owned_by": "stand-in"} for m in self.server.models]})
        self.plain(404, {"error": {"message": "not here", "type": "not_found_error"}})

    def event(self, data, name=None):
        s = (f"event: {name}\n" if name else "") + "data: " + (data if isinstance(data, str) else json.dumps(data)) + "\n\n"
        b = s.encode()
        self.wfile.write(b"%x\r\n%s\r\n" % (len(b), b)); self.wfile.flush()
        if self.server.slow:
            time.sleep(self.server.slow)

    def do_POST(self):
        if "chunked" in (self.headers.get("transfer-encoding") or ""):
            raw = b""
            while n := int(self.rfile.readline().split(b";")[0], 16):
                raw += self.rfile.read(n); self.rfile.readline()
            self.rfile.readline()
        else:
            raw = self.rfile.read(int(self.headers.get("content-length") or 0))
        if self.headers.get("content-encoding"):
            self.note(encoding=self.headers["content-encoding"], size=len(raw))
            return self.plain(415, {"error": {"message": "compressed"}})
        body = json.loads(raw or b"{}")
        self.server.last = body
        self.server.asked += 1
        path = self.path.split("?")[0]
        tools = names(body.get("tools"))
        model = body.get("model") or path.rsplit("/", 1)[-1].split(":")[0]
        self.note(model=model, tools=[(n or "") + "|" + t for n, t in tools], stream=body.get("stream"), size=len(raw))
        if self.server.fail:
            code, words = self.server.fail
            return self.plain(code, {"type": "error", "error": {"type": "authentication_error", "message": words}})
        if path.endswith(("count_tokens", "input_tokens", ":countTokens")):
            return self.plain(200, {"input_tokens": 100, "totalTokens": 100})
        call = next(((n, t) for n, t in tools if "observe" in t), None)
        # A tool of the agent's own to call instead, with what: for spikes/agents-terminal.
        self.args = "{}"
        if wants := getattr(self.server, "wants", None):
            call = next(((n, t) for n, t in tools if t.lower() in wants[0]), None)
            self.args = json.dumps(wants[1])
        # A model of OpenAI's that Codex gives its tools as one, which runs a script.
        more = [x for i in body.get("input", []) if isinstance(i, dict) and i.get("type") == "additional_tools" for x in names(i["tools"])]
        if ("functions", "exec") in more:
            self.server.seen[-1]["tools"] += [(n or "") + "|" + t for n, t in more]
            call = ("functions", "exec")
        answered = any(sign in raw for sign in (RESULT.encode(), b"toolu_1", b"call_1", b"functionResponse"))
        if answered or (self.server.asked > 6 and not getattr(self.server, "each", False)):
            call = None
        self.script = self.server.script.pop(0) if self.server.script else None
        if self.server.keep:
            open(self.server.keep, "ab").write(raw + b"\n")
        if not (body.get("stream") or "stream" in path.lower()):
            return self.plain(200, self.whole(path, model))
        self.send_response(200)
        self.send_header("content-type", "text/event-stream")
        self.send_header("transfer-encoding", "chunked")
        self.end_headers()
        try:
            if path.endswith("/messages"): self.anthropic(model, call)
            elif path.endswith("/responses"): self.openai(model, call)
            elif path.endswith("/chat/completions"): self.chat(model, call)
            else: self.gemini(model, call)
            self.wfile.write(b"0\r\n\r\n"); self.wfile.flush()
        except OSError:
            self.server.seen.append({"cancelled": self.path})
            self.close_connection = True

    def whole(self, path, model):
        if path.endswith("/messages"):
            return {"id": "msg_1", "type": "message", "role": "assistant", "model": model, "content": [{"type": "text", "text": TEXT}],
                    "stop_reason": "end_turn", "stop_sequence": None, "usage": {"input_tokens": 10, "output_tokens": 5}}
        if path.endswith("/chat/completions"):
            return {"id": "c1", "object": "chat.completion", "created": 1, "model": model, "choices": [{"index": 0, "finish_reason": "stop",
                    "message": {"role": "assistant", "content": TEXT}}], "usage": {"prompt_tokens": 10, "completion_tokens": 5, "total_tokens": 15}}
        return {"candidates": [{"content": {"role": "model", "parts": [{"text": TEXT}]}, "finishReason": "STOP"}],
                "usageMetadata": {"promptTokenCount": 10, "candidatesTokenCount": 5, "totalTokenCount": 15}}

    def anthropic(self, model, call):
        e = lambda t, **d: self.event({"type": t, **d}, t)
        e("message_start", message={"id": "msg_%d" % time.time_ns(), "type": "message", "role": "assistant", "model": model, "content": [],
            "stop_reason": None, "stop_sequence": None, "usage": {"input_tokens": 10, "output_tokens": 1}})
        if call:
            e("content_block_start", index=0, content_block={"type": "tool_use", "id": "toolu_1", "name": call[1], "input": {}})
            e("content_block_delta", index=0, delta={"type": "input_json_delta", "partial_json": self.args})
        else:
            e("content_block_start", index=0, content_block={"type": "text", "text": ""})
            for w in TEXT.split(" "):
                e("content_block_delta", index=0, delta={"type": "text_delta", "text": w + " "})
        e("content_block_stop", index=0)
        e("message_delta", delta={"stop_reason": "tool_use" if call else "end_turn", "stop_sequence": None}, usage={"output_tokens": 5})
        e("message_stop")

    def openai(self, model, call):
        rid = "resp_%d" % time.time_ns()
        base = {"id": rid, "object": "response", "created_at": 1, "model": model, "output": []}
        e = lambda t, **d: self.event({"type": t, **d}, t)
        e("response.created", response={**base, "status": "in_progress"})
        if call and call[1] == "exec":
            item = {"type": "custom_tool_call", "id": "ctc_1", "call_id": "call_1", "name": "exec", "namespace": "functions", "status": "completed",
                    "input": "text(JSON.stringify(ALL_TOOLS.map(t => t.name))); const r = await tools.mcp__skyarch__observe({}); text(JSON.stringify(r));"}
            e("response.output_item.added", output_index=0, item={**item, "input": "", "status": "in_progress"})
        elif call:
            item = {"type": "function_call", "id": "fc_1", "call_id": "call_1", "name": call[1], "arguments": "{}", "status": "completed"}
            if call[0]:
                item["namespace"] = call[0]
            e("response.output_item.added", output_index=0, item={**item, "arguments": "", "status": "in_progress"})
        else:
            item = {"type": "message", "id": "m_1", "role": "assistant", "status": "completed",
                    "content": [{"type": "output_text", "text": TEXT, "annotations": []}]}
            e("response.output_item.added", output_index=0, item={**item, "content": [], "status": "in_progress"})
            e("response.content_part.added", item_id="m_1", output_index=0, content_index=0, part={"type": "output_text", "text": "", "annotations": []})
            e("response.output_text.delta", item_id="m_1", output_index=0, content_index=0, delta=TEXT)
        e("response.output_item.done", output_index=0, item=item)
        e("response.completed", response={**base, "status": "completed", "output": [item], "usage": {"input_tokens": 10,
            "input_tokens_details": {"cached_tokens": 0}, "output_tokens": 5, "output_tokens_details": {"reasoning_tokens": 0}, "total_tokens": 15}})

    def chat(self, model, call):
        def c(delta, finish=None, **more):
            self.event({"id": "c1", "object": "chat.completion.chunk", "created": 1, "model": model,
                        "choices": [{"index": 0, "delta": delta, "finish_reason": finish}], **more})
        c({"role": "assistant", "content": ""})
        if call:
            c({"tool_calls": [{"index": 0, "id": "call_1", "type": "function", "function": {"name": call[1], "arguments": self.args}}]})
        else:
            c({"content": TEXT})
        c({}, "tool_calls" if call else "stop", usage={"prompt_tokens": 10, "completion_tokens": 5, "total_tokens": 15})
        self.event("[DONE]")

    def gemini(self, model, call):
        if self.script:
            call = (None, None)
        part = {"functionCall": self.script} if self.script else {"functionCall": {"name": call[1], "args": {"toolSummary": "look"} if call[1].startswith("mcp_skyarch") else {}}} if call else {"text": TEXT}
        self.event({"candidates": [{"content": {"role": "model", "parts": [part]}, "finishReason": "STOP", "index": 0}], "modelVersion": model,
                    "usageMetadata": {"promptTokenCount": 10, "candidatesTokenCount": 5, "totalTokenCount": 15}})


def serve(port, models, tls=None, fail=None, slow=0):
    s = http.server.ThreadingHTTPServer(("127.0.0.1", port), Handler)
    s.daemon_threads = True
    s.script, s.keep = [], None  # calls of Gemini's to make, one a request; a file for what was asked
    s.seen, s.models, s.fail, s.slow, s.asked = [], models, fail, slow, 0
    if tls:
        c = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER); c.load_cert_chain(*tls)
        s.socket = c.wrap_socket(s.socket, server_side=True)
    threading.Thread(target=s.serve_forever, daemon=True).start()
    return s
