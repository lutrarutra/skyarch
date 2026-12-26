"""Runs one agent, as skyarch starts it, against the stand-in, in a box with a home of its own and no network
but loopback: `box.sh AGENT API MODE`. MODE: direct (the agent has the key) or gateway (it has a token).
Prints what was asked of the service, which tools the model was offered, what the agent tried to reach, and
where the key and the token turned up. Draft."""
import json, os, re, socket, struct, subprocess, sys, threading, time

sys.path.insert(0, "/box/src")
import gate as gateway, standin

AGENT, API, MODE = sys.argv[1:4]
KEY, TOKEN = "sk-made-up-KEY-0123456789", "skyarch-run-TOKEN-abcdef"
MODEL = {"messages": "claude-sonnet-5-5", "responses": "gpt-6-sol", "chat": "qwen-local", "gemini": "gemini-helium"}[API]
if os.environ.get("MODEL"):
    MODEL = os.environ["MODEL"]
NOTES = "/box/notes"
WORDS = "You carry out requests with skyarch's tools."
tried = []


def dns():
    s = socket.socket(socket.AF_INET, socket.SOCK_DGRAM); s.bind(("127.0.0.1", 53))
    while True:
        q, who = s.recvfrom(4096)
        n, i = [], 12
        while q[i]:
            n.append(q[i + 1:i + 1 + q[i]].decode()); i += q[i] + 1
        tried.append(".".join(n))
        s.sendto(q[:2] + b"\x81\x83" + q[4:6] + b"\0\0\0\0\0\0" + q[12:i + 5], who)


threading.Thread(target=dns, daemon=True).start()
gateway.certificate()
fail = json.loads(os.environ["FAIL"]) if os.environ.get("FAIL") else None
if MODE == "gateway":
    up = standin.serve(9443, [MODEL, "other-model"], tls=("/tmp/c", "/tmp/k"), fail=fail)
    gate = gateway.Gate(open(NOTES + "/gateway-log", "w"))
    how = {"messages": "x-api-key", "gemini": "x-goog-api-key"}.get(API, "bearer")
    gate.allow(os.getpid(), token=TOKEN, key=KEY, key_in=how, url="https://localhost:9443", speaks=API, model=MODEL, requests=50)
    BASE, SECRET = f"http://127.0.0.1:{gate.port}", TOKEN
else:
    up = standin.serve(9001, [MODEL, "other-model"], fail=fail)
    BASE, SECRET = "http://127.0.0.1:9001", KEY
time.sleep(1)

own, run = "/box/own", "/box/run"
for d in (own + "/config", own + "/agent", own + "/anthropic", own + "/private", own + "/cache", *(f"{run}/{x}" for x in
          ("home", "tmp", "work", "state", "log", "run", "config", "data"))):
    os.makedirs(d, exist_ok=True)
env = {"HOME": run + "/home", "TMPDIR": run + "/tmp", "PATH": "/usr/bin", "LANG": "C.UTF-8"}
server = {"command": "/box/src/mcp.py", "args": ["mcp"], "env": {"XDG_RUNTIME_DIR": "/run"}}
out = []


class Talk:
    def __init__(self, args, env):
        self.p = subprocess.Popen(args, env=env, cwd=run + "/work", stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                                  stderr=open(NOTES + "/stderr", "w"), text=True)
        self.lines, self.more = [], threading.Condition()
        threading.Thread(target=self.read, daemon=True).start()

    def read(self):
        for l in self.p.stdout:
            with self.more:
                try:
                    self.lines.append(json.loads(l))
                except ValueError:
                    self.lines.append({"text": l})
                self.more.notify_all()
        with self.more:
            self.lines.append({"closed": True}); self.more.notify_all()

    def send(self, m):
        self.p.stdin.write(json.dumps(m) + "\n"); self.p.stdin.flush()

    def wait(self, want, limit=60):
        end, i = time.time() + limit, 0
        while True:
            with self.more:
                while i >= len(self.lines):
                    if not self.more.wait(max(0.01, end - time.time())) and time.time() > end:
                        return {"timeout": True}
                m = self.lines[i]; i += 1
            if want(m) or m.get("closed"):
                return m


def claude():
    env.update({"CLAUDE_CONFIG_DIR": own + "/config", "ANTHROPIC_CONFIG_DIR": own + "/anthropic", "ENABLE_CLAUDEAI_MCP_SERVERS": "false",
                "MCP_TOOL_TIMEOUT": "600000", "CLAUDE_CODE_MCP_TOOL_IDLE_TIMEOUT": "0", "CLAUDE_CODE_MCP_AUTO_BACKGROUND_MS": "0"})
    for on in ("DISABLE_UPDATES", "DISABLE_AUTOUPDATER", "CLAUDE_CODE_SKIP_PROMPT_HISTORY", "CLAUDE_CODE_DISABLE_CLAUDE_MDS",
               "CLAUDE_CODE_DISABLE_AUTO_MEMORY", "CLAUDE_CODE_DISABLE_OFFICIAL_MARKETPLACE_AUTOINSTALL"):
        env[on] = "1"
    if os.environ.get("QUIET"):
        env["CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC"] = "1"
    env["ANTHROPIC_BASE_URL"] = BASE
    env["ANTHROPIC_API_KEY" if os.environ.get("AS_KEY") else "ANTHROPIC_AUTH_TOKEN"] = SECRET
    t = Talk(["/box/x/claude", "-p", "--input-format", "stream-json", "--output-format", "stream-json", "--verbose", "--tools", "WebSearch",
              "--strict-mcp-config", "--no-session-persistence", "--mcp-config", json.dumps({"mcpServers": {"skyarch": server}}),
              "--allowedTools", "mcp__skyarch,WebSearch", "--permission-mode", "dontAsk", "--permission-prompts", "none",
              "--system-prompt", WORDS, "--model", MODEL], env)
    t.send({"type": "user", "message": {"role": "user", "content": [{"type": "text", "text": "What is on the screen?"}]}})
    r = t.wait(lambda m: m.get("type") == "result")
    init = next((m for m in t.lines if m.get("subtype") == "init"), {})
    return t, r.get("result") or r, {"its tools": init.get("tools"), "key from": init.get("apiKeySource"), "model": init.get("model")}


def codex():
    env.update({"CODEX_HOME": own + "/config", "CODEX_SQLITE_HOME": run + "/state", "SKYARCH_MODEL_KEY": SECRET})
    args = ["/box/x/codex/bin/codex", "app-server"]
    for s in ('cli_auth_credentials_store="file"', 'mcp_oauth_credentials_store="file"', "check_for_update_on_startup=false",
              'history.persistence="none"', f'log_dir="{run}/log"', 'model_providers.shared.name="Shared"',
              f'model_providers.shared.base_url="{BASE}/v1"', 'model_providers.shared.env_key="SKYARCH_MODEL_KEY"',
              'model_providers.shared.wire_api="responses"'):
        args += ["-c", s]
    if os.environ.get("QUIET"):
        args += ["-c", "analytics.enabled=false"]
    for f in ("shell_tool unified_exec computer_use browser_use browser_use_external in_app_browser apps plugins image_generation "
              "browser_use_full_cdp_access in_app_local_automation remote_plugin tool_suggest skill_mcp_dependency_install view_image "
              "multi_agent goals sleep_tool hooks").split():
        args += ["--disable", f]
    t = Talk(args, env)
    t.send({"id": 1, "method": "initialize", "params": {"clientInfo": {"name": "skyarch", "title": "skyarch", "version": "0"}}})
    t.wait(lambda m: m.get("id") == 1); t.send({"method": "initialized"})
    t.send({"id": 3, "method": "account/read", "params": {}})
    account = t.wait(lambda m: m.get("id") == 3).get("result")
    s = dict(server, default_tools_approval_mode="approve", startup_timeout_sec=30)
    t.send({"id": 2, "method": "thread/start", "params": {"cwd": run + "/work", "approvalPolicy": "never", "sandbox": "read-only",
        "developerInstructions": WORDS, "ephemeral": True, "model": MODEL, "modelProvider": "shared", "config": {"mcp_servers": {"skyarch": s},
        "web_search": "disabled", "agents": {"enabled": False}, "tools": {"experimental_request_user_input": {"enabled": False}, "update_plan": {"enabled": False}}}}})
    r = t.wait(lambda m: m.get("id") == 2)
    if "result" not in r:
        return t, r, {}
    t.send({"id": 6, "method": "turn/start", "params": {"threadId": r["result"]["thread"]["id"], "input": [{"type": "text", "text": "What is on the screen?"}]}})
    d = t.wait(lambda m: m.get("method") == "turn/completed", 90)
    said = [m["params"]["item"]["text"] for m in t.lines if m.get("method") == "item/completed" and m["params"]["item"]["type"] == "agentMessage"]
    warned = [m["params"].get("message") or m["params"] for m in t.lines if m.get("method") in ("warning", "error", "configWarning")]
    return t, said or d, {"account": account, "warnings": warned}


def pi():
    env.update({"PI_CODING_AGENT_DIR": own + "/agent", "PI_OFFLINE": "1", "SKYARCH_MODEL_KEY": SECRET})
    api, path = {"messages": ("anthropic-messages", ""), "responses": ("openai-responses", "/v1"), "chat": ("openai-completions", "/v1"),
                 "gemini": ("google-generative-ai", "/v1beta")}[API]
    json.dump({"cacheWarming": "off"}, open(own + "/agent/settings.json", "w"))
    json.dump({"mcpServers": {"skyarch": dict(server, exposure="direct", timeout=600)}, "autoEnableCodemode": False}, open(own + "/agent/mcp.json", "w"))
    json.dump({"providers": {"shared": {"name": "Shared", "baseUrl": BASE + path, "api": api, "apiKey": "$SKYARCH_MODEL_KEY",
        "models": [{"id": MODEL, "input": ["text", "image"]}]}}}, open(own + "/agent/models.json", "w"))
    t = Talk(["/box/x/pi/pi", "--mode", "rpc", "--no-session", "--no-extensions", "--no-skills", "--no-prompt-templates", "--no-context-files",
              "--no-approve", "--system-prompt", WORDS, "--extension", "builtin:mcp", "--tools", "mcp__skyarch__observe,mcp__skyarch__todo"], env)
    t.send({"id": "m", "type": "set_model", "provider": "shared", "modelId": MODEL})
    r = t.wait(lambda m: m.get("id") == "m")
    if not r.get("success"):
        return t, r, {}
    t.send({"id": "p", "type": "prompt", "message": "What is on the screen?"})
    t.wait(lambda m: m.get("type") == "agent_settled")
    last = [m["message"] for m in t.lines if m.get("type") == "message_end" and m["message"].get("role") == "assistant"]
    return t, last[-1].get("errorMessage") or last[-1]["content"] if last else t.lines[-3:], {}


def opencode():
    allow = [f"skyarch_{n}" for n in ("observe", "todo")]
    rules = [{"action": "*", "resource": "*", "effect": "deny"}] + [{"action": n, "resource": "*", "effect": "allow"} for n in allow]
    pol = lambda a, r, e: {"action": a, "resource": r, "effect": e}
    package = {"chat": "@opencode/ai/providers/openai-compatible", "messages": "@opencode/ai/providers/anthropic",
               "responses": "@opencode/ai/providers/openai", "gemini": "@opencode/ai/providers/google"}[API]
    conf = {"default_agent": "skyarch", "agents": {**{n: {"disabled": True} for n in ("title", "summary", "general", "explore", "build", "plan")},
        "skyarch": {"mode": "primary", "description": "x", "system": WORDS, "permissions": rules}}, "permissions": rules,
        "policies": [pol("tool.use", "*", "deny")] + [pol("tool.use", n + ":*", "allow") for n in allow] + [pol("mcp.use", "*", "deny"),
        pol("mcp.use", "skyarch", "allow"), pol("plugin.use", "*", "deny"), pol("skill.use", "*", "deny"), pol("websearch.use", "*", "deny")],
        "mcp": {"servers": {"skyarch": {"type": "local", "command": ["/box/src/mcp.py", "mcp"], "environment": {"XDG_RUNTIME_DIR": "/run"},
        "codemode": False, "timeout": {"execution": 600000}}}}, "update": "disable", "share": "disabled", "snapshots": False, "automations": False,
        "warming": False, "compaction": {"background": False}, "formatter": False, "lsp": False,
        "providers": {"shared": {"name": "Shared", "env": ["SKYARCH_MODEL_KEY"], "package": package,
            "settings": {"baseURL": BASE + {"gemini": "/v1beta"}.get(API, "/v1")}, "models": {MODEL: {"name": MODEL}}}}}
    env.update({"XDG_RUNTIME_DIR": run + "/run", "XDG_CONFIG_HOME": run + "/config", "XDG_DATA_HOME": run + "/data", "XDG_STATE_HOME": run + "/state",
                "XDG_CACHE_HOME": own + "/cache", "OPENCODE_DB": own + "/private/opencode.db", "OPENCODE_CONFIG_CONTENT": json.dumps(conf),
                "OPENCODE_FLAGS": "media_blob", "npm_config_offline": "true", "npm_config_git": "/usr/bin/false", "SKYARCH_MODEL_KEY": SECRET})
    for off in ("PROJECT_CONFIG", "CLAUDE_CODE", "AUTOUPDATE", "FREE_MODELS", "FILEWATCHER"):
        env["OPENCODE_DISABLE_" + off] = "1"
    t = Talk(["/box/x/opencode", "acp"], env)
    ask = lambda i, m, p: (t.send({"jsonrpc": "2.0", "id": i, "method": m, "params": p}), t.wait(lambda x: x.get("id") == i and "method" not in x))[1]
    ask(1, "initialize", {"protocolVersion": 1, "clientCapabilities": {}, "clientInfo": {"name": "skyarch", "version": "0"}})
    r = ask(2, "session/new", {"cwd": run + "/work", "mcpServers": []})
    if "result" not in r:
        return t, r, {}
    sid = r["result"]["sessionId"]
    offered = [o.get("value") for c in r["result"].get("configOptions", []) if c.get("id") == "model" for o in c.get("options", [])]
    r = ask(3, "session/set_config_option", {"sessionId": sid, "configId": "model", "value": "shared/" + MODEL})
    if "error" in r:
        return t, r, {"offered": offered[:20]}
    r = ask(5, "session/prompt", {"sessionId": sid, "prompt": [{"type": "text", "text": "What is on the screen?"}]})
    said = "".join(m["params"]["update"]["content"].get("text", "") for m in t.lines if m.get("method") == "session/update"
                   and m["params"]["update"]["sessionUpdate"] == "agent_message_chunk")
    return t, said or r, {"offered": offered[:20]}


def antigravity():
    home = own + "/agy"
    state, conf = home + "/.gemini/antigravity-cli", home + "/.gemini/config"
    for d in (state, conf + "/agents", home + "/tmp", own + "/work"):
        os.makedirs(d, exist_ok=True)
    json.dump({"modelProvider": "gemini", "agentMode": "", "toolPermission": "request-review", "allowNonWorkspaceAccess": False,
        "enableTerminalSandbox": True, "disableSlashCommands": True, "trustedWorkspaces": [own + "/work"], "permissions": {"allow": ["mcp(skyarch/*)"],
        "deny": ["command(*)", "unsandboxed(*)", "write_file(*)", "read_url(*)", "execute_url(*)"]}}, open(state + "/settings.json", "w"))
    open(conf + "/agents/skyarch.md", "w").write("---\nname: skyarch\ndescription: x\ntools: [read_file]\nexcludeDefaultComponents: true\n"
        "inheritCustomizations: false\ninheritMcp: true\nmainAgent: true\nsubagent: false\ncommandExecutionPolicy: \"off\"\n---\n\n# System Prompt\n" + WORDS + "\n")
    json.dump({"mcpServers": {"skyarch": dict(server, tools={"observe": {"eager": True}, "todo": {"eager": True}}, timeoutSeconds=600)}},
              open(conf + "/mcp_config.json", "w"))
    e = {"HOME": home, "TMPDIR": home + "/tmp", "PATH": "/usr/bin", "LANG": "C.UTF-8", "USER": "user", "SHELL": "/bin/bash", "TERM": "dumb",
         "AGY_CLI_DISABLE_AUTO_UPDATE": "true", "DBUS_SESSION_BUS_ADDRESS": "unix:path=/nonexistent",
         "GEMINI_API_KEY": SECRET, "GOOGLE_GEMINI_BASE_URL": BASE}
    listed = subprocess.run(["/box/x/agy", "models"], env=e, cwd=own + "/work", capture_output=True, text=True, timeout=60)
    t = Talk(["/box/x/agy", "--input-format", "stream-json", "--output-format", "stream-json", "--settings", state + "/settings.json",
              "--disable-slash-commands", "--agent", "skyarch", "--model", os.environ.get("AGY_MODEL", "gemini-4-hydrogen-medium")], e)
    t.send({"event": "user", "message": {"content": "What is on the screen?"}})
    r = t.wait(lambda m: m.get("event") == "result", 90)
    return t, r.get("result") or r, {"models": (listed.stdout + listed.stderr)[:600]}


began = time.time()
t, answer, more = {"claude": claude, "codex": codex, "pi": pi, "opencode": opencode, "antigravity": antigravity}[AGENT]()


def tree(pid):
    kids = [int(p) for p in os.listdir("/proc") if p.isdigit() and os.path.exists(f"/proc/{p}/stat")
            and int(open(f"/proc/{p}/stat").read().rsplit(")", 1)[1].split()[1]) == pid]
    return [pid] + [x for k in kids for x in tree(k)]


where = {"key": set(), "token": set()}
for p in tree(t.p.pid):
    for part in ("environ", "cmdline"):
        try:
            b = open(f"/proc/{p}/{part}", "rb").read()
        except OSError:
            continue
        name = open(f"/proc/{p}/comm").read().strip()
        for what, secret in (("key", KEY), ("token", TOKEN)):
            if secret.encode() in b:
                where[what].add(f"{part} of {name}")
for pid, name in ((gate.pid, "gateway"),) if MODE == "gateway" else ():
    for part in ("environ", "cmdline"):
        if KEY.encode() in open(f"/proc/{pid}/{part}", "rb").read():
            where["key"].add(f"{part} of {name}")
    more["gateway memory"] = next(l.split(None, 1)[1].strip() for l in open(f"/proc/{pid}/status") if l.startswith("VmHWM"))
time.sleep(float(os.environ.get("STAY", "3")))
t.p.stdin.close()
try:
    t.p.wait(10)
except subprocess.TimeoutExpired:
    t.p.kill()
for top in ("/box/own", "/box/run", NOTES):
    for d, _, files in os.walk(top):
        for f in files:
            try:
                b = open(os.path.join(d, f), "rb").read()
            except OSError:
                continue
            for what, secret in (("key", KEY), ("token", TOKEN)):
                if secret.encode() in b:
                    where[what].add(os.path.join(d, f))
print(f"== {AGENT} / {API} / {MODE}: {time.time() - began:.1f} s")
print("answer:", str(answer)[:900])
for k, v in more.items():
    print(f"{k}:", str(v)[:900])
for s in up.seen:
    print("  asked:", json.dumps({k: v for k, v in s.items() if k not in ("headers",)})[:900])
print("headers:", sorted({h for s in up.seen for h in s.get("headers", [])}))
print("tool calls:", open(NOTES + "/calls").read().split() if os.path.exists(NOTES + "/calls") else None)
print("looked up:", sorted({n: tried.count(n) for n in tried}.items()))
print("key in:", sorted(where["key"]), " token in:", sorted(where["token"]))
if os.path.exists(NOTES + "/gateway-log"):
    print("gateway said:", open(NOTES + "/gateway-log").read()[:900])
if os.environ.get("SHOW"):
    print("stderr:", open(NOTES + "/stderr").read()[-3000:])
    for m in t.lines[-int(os.environ["SHOW"]):]:
        print("  line:", json.dumps(m)[:700])
    b = getattr(up, 'last', {})
    print("body:", {k: (v if len(json.dumps(v)) < 200 else "...") for k, v in b.items()})
    for i in b.get("input", []) or b.get("contents", []):
        print("  item:", json.dumps(i)[:1500])
