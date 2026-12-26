"""The model of the system's agent, in the box: OpenAI's chat completions on port 9001. It does what the words of
skyarchd tell a model to do, and nothing else: so what is tried is whether those say enough. Notes all it is asked in
/box/out/asked."""
import http.server, json, re, time

SAYS = [  # what a tool's answer has in it, and the sentence for the person
    (r"shows it in its terminal and asks there", "Your own version of skyarch is ready. Your coding agent asks in its terminal whether you want to use it."),
    (r"said yes to their own version of skyarch, and it starts in", "It starts now: the bar and this chat are gone for a moment."),
    (r"said yes to their own version of skyarch. It starts when", "You said yes. Your own version starts when you log out and in again."),
    (r"said no to using", "You said no, so nothing is switched. Tell your coding agent what you want different."),
    (r"needs the tools that build it", "This computer first needs the free tools that build skyarch, a download from Arch Linux."),
    (r"what it is going to do, or asks", "Your coding agent has said in its terminal what it will do, and waits for your answer there."),
    (r"asks the user something", "Your coding agent asks you something in its terminal."),
    (r"still works on it", "Your coding agent still works on it."),
]


def text(message):
    said = message.get("content") or ""
    return said if isinstance(said, str) else "\n".join(p.get("text", "") for p in said)


def answer(messages):
    last = text(messages[-1])
    if messages[-1]["role"] == "tool":
        said = next((words for sign, words in SAYS if re.search(sign, last)), "It didn't work: " + last[:300])
        more = {"minutes": 120} if "call development with minutes 120" in last.lower() else None
        return said, more and ("development", more)
    wish = last.rsplit("The user's request: ", 1)[-1]
    if "week in the clock" in wish:
        return "", ("develop", {"task": "Show the number of the week beside the clock on the top bar.", "skyarch": True,
                                "why": "No setting of the clock has the week."})
    if "yes, bring it back" in wish:
        return "", ("develop", {"task": "Bring my week in the clock to the new version of skyarch.", "skyarch": True, "why": "The update left it behind."})
    if re.search(r"offer that in one sentence", last):
        return ("It is a fine day. By the way, skyarch was updated, and your week in the clock isn't in use since: shall I have your "
                "coding agent bring it to the new version?"), None
    return "It is a fine day.", None


class Handler(http.server.BaseHTTPRequestHandler):
    def log_message(self, *a):
        pass

    def do_GET(self):
        body = json.dumps({"object": "list", "data": [{"id": "m", "object": "model"}]}).encode()
        self.send_response(200)
        self.send_header("content-length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def do_POST(self):
        body = json.loads(self.rfile.read(int(self.headers["content-length"])))
        messages = body["messages"]
        names = [t["function"]["name"] for t in body.get("tools", [])]
        said, call = answer(messages)
        with open("/box/out/asked", "a") as f:
            f.write(json.dumps({"at": time.strftime("%T"), "role": messages[-1]["role"], "text": text(messages[-1]), "said": said, "call": call}) + "\n")
        self.send_response(200)
        self.send_header("content-type", "text/event-stream")
        self.end_headers()

        def chunk(delta, end=None):
            one = {"id": "c", "object": "chat.completion.chunk", "created": 1, "model": "m", "choices": [{"index": 0, "delta": delta, "finish_reason": end}]}
            self.wfile.write(b"data: " + json.dumps(one).encode() + b"\n\n")
        chunk({"role": "assistant", "content": said})
        if call:
            name = next(n for n in names if n.endswith("__" + call[0]))
            chunk({"tool_calls": [{"index": 0, "id": f"call_{time.time_ns()}", "type": "function",
                                   "function": {"name": name, "arguments": json.dumps(call[1])}}]})
        chunk({}, "tool_calls" if call else "stop")
        self.wfile.write(b"data: [DONE]\n\n")


http.server.ThreadingHTTPServer(("127.0.0.1", 9001), Handler).serve_forever()
