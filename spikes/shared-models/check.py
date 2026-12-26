"""The gateway by itself, in the box: `box.sh check`. Draft."""
import http.client, json, os, subprocess, sys, threading, time
sys.path.insert(0, "/box/src")
import gate, standin
KEY, TOKEN = "sk-made-up-KEY-0123456789", "skyarch-run-TOKEN-abcdef"
gate.certificate()
up = standin.serve(9443, ["m"], tls=("/tmp/c", "/tmp/k"))
local = standin.serve(9001, ["qwen"])


log = open("/box/notes/log", "a")
g = gate.Gate(log)
PORT = g.port
GRANT = {"token": TOKEN, "key": KEY, "key_in": "bearer", "url": "https://localhost:9443", "speaks": "chat", "model": "m", "requests": 1000}
mine = g.allow(os.getpid(), **GRANT)
g.allow(os.getpid(), **{**GRANT, "token": "LOCAL", "key": None, "url": "http://127.0.0.1:9001", "model": "qwen"})


BODY = {"model": "m", "stream": True, "messages": [{"role": "user", "content": "hi"}]}


def ask(port=PORT, method="POST", path="/v1/chat/completions", token=TOKEN, body=BODY, conn=None, **headers):
    c = conn or http.client.HTTPConnection("127.0.0.1", port, timeout=20)
    raw = body if isinstance(body, bytes) else json.dumps(body).encode()
    c.request(method, path, raw, {"authorization": "Bearer " + token, "content-type": "application/json", **headers})
    r = c.getresponse()
    return r.status, r.read().decode()


def is_(what, got, want):
    print("ok  " if got == want else "BAD ", what, "->", got)


is_("a request", ask()[0], 200)
is_("the local model, by the same address", ask(token="LOCAL", body={**BODY, "model": "qwen"})[0], 200)
is_("... which gets no key or token", local.seen[-1]["key"], None)
is_("another token", ask(token="guess")[0], 401)
is_("no token", ask(token="")[0], 401)
is_("another model", ask(body={**BODY, "model": "dear"})[0], 403)
for p in ("/v1/files", "/v1/models", "/v1/organization/costs", "/v1/chat/completions/../files", "/v1/responses"):
    is_("path " + p, ask(path=p)[0], 404)
is_("GET", ask(method="GET")[0], 404)
is_("a page from elsewhere (Origin)", ask(origin="https://evil.example")[0], 403)
is_("a page's question before it (OPTIONS)", ask(method="OPTIONS", origin="https://evil.example")[0], 403)
is_("a page without Origin (Sec-Fetch)", ask(**{"sec-fetch-site": "cross-site"})[0], 403)
is_("another name for this address (DNS rebinding)", ask(host="evil.example:%d" % PORT)[0], 403)
is_("localhost for a name", ask(host="localhost:%d" % PORT)[0], 403)
up.fail = (401, f"Incorrect API key provided: {KEY}")
g.allow(os.getpid(), **{**GRANT, "token": "ONCE"}); s, b = ask(token="ONCE")
is_("the service refuses the key", (s, KEY in b, "***" in b), (401, False, True))
up.fail = (429, "slow down"); is_("the service's 429 passes", ask()[0], 429)
up.fail = None
# Streaming: when the first and the last part come.
up.slow = 0.4
c = http.client.HTTPConnection("127.0.0.1", PORT); t = time.time()
c.request("POST", "/v1/chat/completions", json.dumps(BODY), {"authorization": "Bearer " + TOKEN})
r = c.getresponse(); r.read1(100); first = time.time() - t; r.read(); last = time.time() - t
print(f"     streaming: first part after {first:.2f} s, last after {last:.2f} s"); is_("parts come as they are written", first < 0.4 < last, True)
# Cancelling while the service is quiet.
up.slow = 1.5; n = len(up.seen)
c = http.client.HTTPConnection("127.0.0.1", PORT); c.request("POST", "/v1/chat/completions", json.dumps(BODY), {"authorization": "Bearer " + TOKEN})
c.getresponse().read1(10); c.sock.close() if c.sock else None; c.close(); time.sleep(4)
is_("the agent gone, the service is let go", any("cancelled" in s for s in up.seen[n:]), True)
up.slow = 0


def peak():
    return int(next(l.split()[1] for l in open(f"/proc/{g.pid}/status") if l.startswith("VmHWM"))) / 1024


a = peak()
big = json.dumps({**BODY, "messages": [{"role": "user", "content": "x" * (20 << 20)}]}).encode()
t = time.time(); is_("20 MB of pictures", ask(body=big)[0], 200); print(f"     took {time.time() - t:.2f} s; most memory {a:.0f} -> {peak():.0f} MB")
is_("... unchanged", up.seen[-1]["size"], len(big))
is_("over 64 MB", ask(body=b"x" * 10, **{"content-length": str(65 << 20)})[0], 413)
out = []
ts = [threading.Thread(target=lambda: out.append(ask()[0])) for _ in range(40)]; [x.start() for x in ts]; [x.join() for x in ts]
is_("40 at once", out.count(200), 40)
t = time.time(); [ask() for _ in range(50)]; print(f"     {(time.time() - t) / 50 * 1000:.1f} ms a request, a new TLS connection each")
b = open(f"/proc/{g.pid}/cmdline").read() + open("/box/notes/log").read()
is_("key or token in its arguments or log", KEY in b or TOKEN in b, False)
def opens(what):
    try:
        return bool(open(f"/proc/{g.pid}/{what}", "rb"))
    except PermissionError:
        return False


is_("another program of the user's opens its memory, its variables", (opens("mem"), opens("environ")), (False, False))
is_("the largest core dump", next(l.split()[4] for l in open(f"/proc/{g.pid}/limits") if l.startswith("Max core")), "0")
# Kept to one process and what it starts.
curl = ["curl", "-s", "-o", "/dev/null", "-w", "%{http_code}", f"http://127.0.0.1:{PORT}/v1/chat/completions", "-H", "Authorization: Bearer " + TOKEN, "-d", json.dumps(BODY)]
is_("one its process starts", subprocess.run(curl, capture_output=True, text=True).stdout, "200")
other = subprocess.Popen(["sleep", "60"]); g.allow(other.pid, **{**GRANT, "token": "OTHER"})
is_("the token of another process", ask(token="OTHER")[0], 403)
t = time.time(); g.allow(None, **{**GRANT, "token": "NOBODY"}); is_("a token before its process is known", ask(token="NOBODY")[0], 403)
print(f"     after {time.time() - t:.1f} s")
# The person is asked, not the agent stopped.
few = g.allow(os.getpid(), **{**GRANT, "token": "FEW", "requests": 2}); out = []
is_("two requests", [ask(token="FEW")[0] for _ in range(2)], [200, 200])
w = threading.Thread(target=lambda: out.append(ask(token="FEW")[0])); w.start(); time.sleep(1.5)
is_("the third waits, and the daemon is told", (out, g.told[-1]), ([], {"used_up": {"id": few}}))
g.order("more", id=few, requests=1); w.join(5); is_("... and goes on with the person's yes", out, [200])
w = threading.Thread(target=lambda: out.append(ask(token="FEW")[0])); w.start(); time.sleep(1)
g.order("no_more", id=few); w.join(5); is_("... or not, with their no", out, [200, 403])
# A refused key.
up.fail = (401, f"wrong {KEY}"); bad = g.allow(os.getpid(), **{**GRANT, "token": "BAD"}); n = len(up.seen)
is_("a refused key, asked with five times", [ask(token="BAD")[0] for _ in range(5)], [401] * 5)
is_("... reached the service once, and the daemon is told", (len(up.seen) - n, g.told[-1]), (1, {"key_refused": {"id": bad}}))
up.fail = None
g.order("end", id=mine); is_("after the run", ask()[0], 401)
new = gate.Gate(log, ca=False); new.allow(os.getpid(), **GRANT)
is_("a service with a certificate nobody vouches for", ask(new.port)[0], 502)
new.p.stdin.close(); is_("it ends with the daemon", new.p.wait(3), 0)
print("     it logged:", sorted(set(open("/box/notes/log").read().splitlines())))
