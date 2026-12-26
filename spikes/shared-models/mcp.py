#!/usr/bin/python3 -I
"""Stands in for `skyarch mcp`: two tools, and a note of the environment it was given."""
import json, os, sys
open(os.environ.get("NOTES", "/box/notes") + "/mcp-env", "a").write(json.dumps(dict(os.environ)) + "\n")
TOOLS = [{"name": n, "description": d, "inputSchema": {"type": "object", "properties": {}}} for n, d in
         [("observe", "What is on the screen"), ("todo", "Keeps a list")]]
for line in sys.stdin:
    m = json.loads(line)
    if "id" not in m:
        continue
    k = m.get("method")
    if k == "initialize":
        r = {"protocolVersion": m["params"]["protocolVersion"], "capabilities": {"tools": {}}, "serverInfo": {"name": "skyarch", "version": "0"}}
    elif k == "tools/list":
        r = {"tools": TOOLS}
    elif k == "tools/call":
        open("/box/notes/calls", "a").write(m["params"]["name"] + "\n")
        r = {"content": [{"type": "text", "text": "stand-in desktop"}], "isError": False}
    else:
        r = {}
    print(json.dumps({"jsonrpc": "2.0", "id": m["id"], "result": r}), flush=True)
