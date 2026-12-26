"""standin.py as a program, for the test of skyarchd's: `serve.py PORT`. Notes each request in /tmp/asked.
With REFUSE in the environment it refuses every key; SLOW are seconds after each piece of an answer; SCRIPT has calls to make, KEEP a file for what is asked."""
import json, os, sys, time
sys.path.insert(0, "/box/src")
import standin


class Noted(list):
    def append(self, one):
        super().append(one)
        with open("/tmp/asked" + ("" if sys.argv[1] == "9001" else "-" + sys.argv[1]), "a") as f:
            f.write(json.dumps(one) + "\n")


s = standin.serve(int(sys.argv[1]), ["m"], fail=(401, "bad key") if os.environ.get("REFUSE") else None,
                  slow=float(os.environ.get("SLOW", 0)))
s.seen = Noted()
s.script, s.keep = json.loads(os.environ.get("SCRIPT", "[]")), os.environ.get("KEEP")
s.each = True
while True:
    time.sleep(1)
