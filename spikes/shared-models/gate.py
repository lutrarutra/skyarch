"""Starts the gateway (crates/skyarch-gateway, its example) in the box as the daemon does, for check.py and run.py."""
import json, subprocess, threading, time


def certificate():
    """/tmp/c and /tmp/k for localhost, vouched for by /tmp/ca.der alone."""
    subprocess.run("""cd /tmp && openssl req -x509 -newkey rsa:2048 -nodes -keyout ca.k -out ca.pem -days 2 -subj /CN=stand-in &&
        openssl x509 -in ca.pem -outform der -out ca.der && openssl req -newkey rsa:2048 -nodes -keyout k -out r -subj /CN=localhost &&
        echo 'subjectAltName=DNS:localhost,IP:127.0.0.1' > ext && openssl x509 -req -in r -CA ca.pem -CAkey ca.k -days 2 -extfile ext -out c""",
                   shell=True, check=True, stderr=subprocess.DEVNULL, stdout=subprocess.DEVNULL)


class Gate:
    def __init__(self, log, ca=True):
        self.p = subprocess.Popen(["/box/gateway"] + ["/tmp/ca.der"] * ca, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=log, text=True)
        self.pid, self.port, self.told, self.id = self.p.pid, json.loads(self.p.stdout.readline())["port"], [], 0
        threading.Thread(target=lambda: self.told.extend(json.loads(l) for l in self.p.stdout), daemon=True).start()

    def order(self, what, **more):
        self.p.stdin.write(json.dumps({what: more}) + "\n"); self.p.stdin.flush(); time.sleep(0.05)

    def allow(self, pid, **grant):
        self.id += 1
        self.order("allow", id=self.id, grant=grant)
        if pid:
            self.order("bind", id=self.id, pid=pid)
        return self.id
