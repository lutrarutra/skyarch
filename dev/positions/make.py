#!/usr/bin/env python3
"""Takes the pictures of the check that finds how a model gives positions: make.py CHROMIUM. Needs Pillow.
Writes crates/skyarch-models/src/positions/*.png and prints the requests for positions.rs, in pixels of 1280x720."""
import html, json, pathlib, re, subprocess, sys, tempfile
from PIL import Image

here = pathlib.Path(__file__).resolve().parent
out = here.parents[1] / "crates/skyarch-models/src/positions"
out.mkdir(exist_ok=True)
for name in ("nursery", "records", "week", "printer", "ledger", "seats"):
    page = f"file://{here}/screens.html#{name}"
    with tempfile.TemporaryDirectory() as profile:
        run = [sys.argv[1], "--headless=new", "--no-sandbox", "--hide-scrollbars", f"--user-data-dir={profile}", "--window-size=1280,720"]
        shot = pathlib.Path(profile, "shot.png")
        subprocess.run([*run, "--force-device-scale-factor=1", f"--screenshot={shot}", page], check=True, capture_output=True)
        dom = subprocess.run([*run, "--dump-dom", page], check=True, capture_output=True, text=True).stdout
        picture = Image.open(shot).convert("RGB")
    assert picture.size == (1280, 720), picture.size
    picture.quantize(128, dither=Image.Dither.NONE).save(out / f"{name}.png", optimize=True)
    for goal, *place in json.loads(html.unescape(re.search(r'data-where="([^"]*)"', dom)[1])):
        print(f"{name}: {goal}: {place}")
