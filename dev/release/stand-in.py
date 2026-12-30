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
import re
import sys
import threading
import urllib.parse
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from xml.sax.saxutils import escape

SECRET = 'a "secret"\\with/odd+signs'
ROOT = os.path.realpath(sys.argv[1])
LOCK = threading.Lock()
PARTS = {}
# The sums that files were put there with, by their names.
SUMS = {}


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
        if place == "public" and self.command in ("GET", "HEAD"):
            return self.give(file) if self.command == "HEAD" or os.path.isfile(file) else self.no_such_page()
        if place != "bucket" or not self.signed(body):
            return self.answer(403)
        query = dict(urllib.parse.parse_qsl(address.query, keep_blank_values=True))
        if "uploads" in query or "uploadId" in query:
            return self.in_parts(file, query, body)
        if self.command == "HEAD":
            return self.give(file, SUMS.get(file))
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
            SUMS[file] = self.headers.get("x-amz-meta-sha256")
        self.answer(200)

    do_GET = do_HEAD = do_PUT = do_POST = do_DELETE = handle_any

    def in_parts(self, file, query, body):
        """A large file: begun, sent in parts, and put together when each is named by its sum."""
        if "uploads" in query:
            upload = f"{len(PARTS)}/+="
            PARTS[upload] = {}
            SUMS[file] = self.headers.get("x-amz-meta-sha256")
            return self.answer(200, f"<InitiateMultipartUploadResult><UploadId>{upload}</UploadId></InitiateMultipartUploadResult>".encode())
        parts = PARTS.get(query["uploadId"])
        if parts is None:
            return self.answer(404)
        if self.command == "DELETE":
            del PARTS[query["uploadId"]]
            return self.answer(204)
        if self.command == "PUT":
            with LOCK:
                if self.broken():
                    self.close_connection = True
                    return self.connection.close()
            tag = f'"{hashlib.md5(body).hexdigest()}"'
            parts[int(query["partNumber"])] = tag, body
            return self.answer(200, ETag=tag)
        named = re.findall(r"<Part><PartNumber>(\d+)</PartNumber><ETag>(.*?)</ETag></Part>", body.decode())
        # All but the last have to be of one size, of 5 MiB or more.
        sizes = [len(parts[n][1]) for n in sorted(parts)]
        if [(int(n), tag) for n, tag in named] != [(n, parts[n][0]) for n in sorted(parts)] or \
                any(size != sizes[0] or size < 5 << 20 for size in sizes[:-1]):
            return self.answer(400)
        os.makedirs(os.path.dirname(file), exist_ok=True)
        with open(file, "wb") as to:
            to.writelines(parts[n][1] for n in sorted(parts))
        del PARTS[query["uploadId"]]
        self.answer(200, b"<CompleteMultipartUploadResult></CompleteMultipartUploadResult>")

    def broken(self):
        try:
            with open(ROOT + ".break") as count:
                left = int(count.read())
        except FileNotFoundError:
            return False
        with open(ROOT + ".break", "w") as count:
            print(max(left - 1, 0), file=count)
        return left == 0

    def no_such_page(self):
        """R2's answer at a public address: a page of 27,150 bytes, which doesn't say how long it is. pacman keeps what it got
        of it when a package is smaller than that, and asks the next server for the rest."""
        self.send_response(404)
        self.send_header("Content-Type", "text/html")
        self.send_header("Transfer-Encoding", "chunked")
        self.end_headers()
        page = b"<!DOCTYPE html>".ljust(27150)
        for part in (page[:4096], page[4096:], b""):
            self.wfile.write(b"%x\r\n%s\r\n" % (len(part), part))

    def give(self, file, said_sum=None):
        if not os.path.isfile(file):
            return self.answer(404, b"" if self.command == "HEAD" else b"no such file")
        with open(file, "rb") as content:
            body = content.read()
        if self.command == "HEAD":
            self.send_response(200)
            self.send_header("Content-Length", str(len(body)))
            if said_sum:
                self.send_header("x-amz-meta-sha256", said_sum)
            return self.end_headers()
        part = re.fullmatch(r"bytes=(\d+)-(\d*)", self.headers.get("Range", ""))
        if part:
            first, last = int(part[1]), int(part[2] or len(body) - 1)
            if first >= len(body):
                return self.answer(416, Content_Range=f"bytes */{len(body)}")
            said = f"bytes {first}-{min(last, len(body) - 1)}/{len(body)}"
            return self.answer(206, body[first:last + 1], Content_Range=said)
        self.answer(200, body)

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
