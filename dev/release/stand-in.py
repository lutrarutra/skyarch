#!/usr/bin/env python3
"""A stand-in for Cloudflare R2, to try publishing without it: on 127.0.0.1 only, with its files in a folder.

  stand-in.py FOLDER       serves; the port is in FOLDER.port

/bucket/… speaks as much S3 as skyarch-release asks for, and takes only what is signed with the key "id" and the secret
in SECRET below. /public/… is the public address: what is there for everybody. Files whose name begins with FOLDER. steer it:

  FOLDER.break N           after N more uploads the connection is cut, each time
  FOLDER.log               what was asked: method, path, cache header
"""

import datetime
import hashlib
import hmac
import os
import sys
import threading
import urllib.parse
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from xml.sax.saxutils import escape

SECRET = 'a "secret"\\with/odd+signs'
ROOT = os.path.realpath(sys.argv[1])
LOCK = threading.Lock()


def mac(key, text):
    return hmac.new(key, text.encode(), hashlib.sha256).digest()


class Asked(BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"

    def log_message(self, *_):
        pass

    def answer(self, code, body=b"", **headers):
        self.send_response(code)
        for name, value in headers.items():
            self.send_header(name.replace("_", "-"), value)
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def signed(self, body):
        """Whether the signature is right (AWS's signature version 4), and the sum of the body that it covers."""
        kind, _, rest = self.headers.get("Authorization", "").partition(" ")
        if kind != "AWS4-HMAC-SHA256":
            return False
        parts = dict(part.strip().split("=", 1) for part in rest.split(","))
        who, day, region, service, end = parts["Credential"].split("/")
        address = urllib.parse.urlsplit(self.path)
        query = "&".join(sorted(address.query.split("&"))) if address.query else ""
        names = parts["SignedHeaders"].split(";")
        if "host" not in names or "x-amz-date" not in names:
            return False
        headers = "".join(f"{name}:{' '.join(self.headers[name].split())}\n" for name in names)
        total = self.headers.get("x-amz-content-sha256") or hashlib.sha256(body).hexdigest()
        if total != "UNSIGNED-PAYLOAD" and total != hashlib.sha256(body).hexdigest():
            return False
        request = "\n".join([self.command, address.path, query, headers, parts["SignedHeaders"], total])
        scope = "/".join([day, region, service, end])
        text = "\n".join(["AWS4-HMAC-SHA256", self.headers["x-amz-date"], scope,
                          hashlib.sha256(request.encode()).hexdigest()])
        key = f"AWS4{SECRET}".encode()
        for part in (day, region, service, end):
            key = mac(key, part)
        good = hmac.new(key, text.encode(), hashlib.sha256).hexdigest()
        return who == "id" and service == "s3" and hmac.compare_digest(good, parts["Signature"])

    def handle_any(self):
        body = self.rfile.read(int(self.headers.get("Content-Length") or 0))
        address = urllib.parse.urlsplit(self.path)
        _, place, key = (address.path + "/").split("/", 2)
        key = urllib.parse.unquote(key.rstrip("/"))
        file = os.path.realpath(os.path.join(ROOT, key))
        with LOCK, open(ROOT + ".log", "a") as log:
            print(self.command, place, key, self.headers.get("Cache-Control", "-"), file=log)
        if not (file + "/").startswith(ROOT + "/"):
            return self.answer(400)
        if place == "public" and self.command == "GET":
            return self.give(file)
        if place != "bucket" or not self.signed(body):
            return self.answer(403)
        if self.command == "GET":
            return self.give(file) if key else self.list(urllib.parse.parse_qs(address.query, keep_blank_values=True))
        if self.command == "DELETE":
            if os.path.exists(file):
                os.remove(file)
            return self.answer(204)
        with LOCK:
            if self.broken():
                self.close_connection = True
                return self.connection.close()
            if self.headers.get("If-None-Match") == "*" and os.path.exists(file):
                return self.answer(412)
            os.makedirs(os.path.dirname(file), exist_ok=True)
            with open(file, "wb") as to:
                to.write(body)
        self.answer(200)

    do_GET = do_PUT = do_DELETE = handle_any

    def broken(self):
        try:
            with open(ROOT + ".break") as count:
                left = int(count.read())
        except FileNotFoundError:
            return False
        with open(ROOT + ".break", "w") as count:
            print(max(left - 1, 0), file=count)
        return left == 0

    def give(self, file):
        if not os.path.isfile(file):
            return self.answer(404, b"no such file")
        with open(file, "rb") as content:
            self.answer(200, content.read())

    def list(self, query):
        prefix, after = query["prefix"][0], query["start-after"][0]
        found = []
        for folder, _, names in os.walk(ROOT):
            found += [os.path.relpath(os.path.join(folder, name), ROOT) for name in names]
        found = sorted(key for key in found if key.startswith(prefix) and key > after)
        # Few at a time, so that more than one page is tried.
        said = "".join(
            f"<Contents><Key>{escape(key)}</Key><LastModified>"
            + datetime.datetime.fromtimestamp(os.path.getmtime(os.path.join(ROOT, key)), datetime.UTC)
            .strftime("%Y-%m-%dT%H:%M:%S.000Z") + "</LastModified></Contents>"
            for key in found[:5])
        more = "true" if len(found) > 5 else "false"
        self.answer(200, f"<ListBucketResult><IsTruncated>{more}</IsTruncated>{said}</ListBucketResult>".encode())


os.makedirs(ROOT, exist_ok=True)
server = ThreadingHTTPServer(("127.0.0.1", 0), Asked)
# Whoever asked may have gone, which is no news here.
server.handle_error = lambda *_: None
with open(ROOT + ".port.new", "w") as port:
    print(server.server_port, file=port)
os.rename(ROOT + ".port.new", ROOT + ".port")
server.serve_forever()
