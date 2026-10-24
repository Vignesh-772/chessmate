#!/usr/bin/env python3
"""Adds the caption band to raw iOS captures, as the Play set has.

    python3 app/store/ios/compose_screenshots.py

Reads app/store/ios/raw/sN.png (simulator captures, 1320x2868) and writes
app/store/ios/screenshots/en-US/NN-name.png at the same size, which is the 6.9"
iPhone size App Store Connect scales down for every smaller iPhone.

The app pixels are unretouched; only the caption and frame are added. Rendering
goes through headless Chrome for the same reason as tools/rasterize_pieces.py:
the type is Fraunces from Google Fonts, and the browser is what draws it right.
"""
import pathlib
import shutil
import subprocess
import sys
import tempfile

from PIL import Image

CHROME = "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome"
W, H = 1320, 2868
HERE = pathlib.Path(__file__).resolve().parent

# Same captions, in the same order, as the Play set in ../listing.md.
SHOTS = [
    ("s0.png", "01-levels.png", "Levels", "Pick a level<br>it actually holds"),
    ("s1.png", "02-offline.png", "Offline", "A real engine,<br>with the wifi off"),
    ("s2.png", "03-online.png", "Online", "Play a friend<br>with a short code"),
    ("s3.png", "04-puzzles.png", "Puzzles", "A new puzzle<br>every day"),
]

PAGE = """<!doctype html><meta charset="utf-8">
<link rel="stylesheet" href="https://fonts.googleapis.com/css2?family=Fraunces:opsz,wght,SOFT,WONK@9..144,300..900,0..100,0..1&family=JetBrains+Mono:wght@500&display=block">
<style>
  html,body{margin:0;width:%(w)dpx;height:%(h)dpx;overflow:hidden}
  body{background:radial-gradient(120%% 90%% at 8%% 0%%,#16291F 0%%,#10201A 42%%,#0A1712 100%%)}
  .label{position:absolute;left:100px;top:150px;font:500 30px "JetBrains Mono",monospace;
    letter-spacing:.32em;text-transform:uppercase;color:#C9A227}
  .head{position:absolute;left:100px;top:205px;font-family:"Fraunces",Georgia,serif;
    font-variation-settings:"SOFT" 40,"WONK" 1,"opsz" 144;font-weight:900;font-size:96px;
    line-height:1.0;letter-spacing:-.025em;color:#F2C14E}
  .frame{position:absolute;left:100px;top:470px;width:1120px;border-radius:64px;overflow:hidden;
    border:3px solid rgba(201,162,39,.35);box-shadow:0 40px 90px rgba(0,0,0,.55)}
  .frame img{display:block;width:100%%}
</style>
<div class="label">%(label)s</div><div class="head">%(head)s</div>
<div class="frame"><img src="file://%(raw)s"></div>
"""


def main():
    if not pathlib.Path(CHROME).exists():
        sys.exit(f"Chrome not found at {CHROME}")
    # fastlane deliver reads screenshots per locale.
    out = HERE / "screenshots" / "en-US"
    out.mkdir(parents=True, exist_ok=True)
    work = pathlib.Path(tempfile.mkdtemp())
    try:
        for raw, name, label, head in SHOTS:
            src = HERE / "raw" / raw
            if not src.exists():
                print(f"skip {name}: no {src.name}")
                continue
            html = work / f"{name}.html"
            html.write_text(PAGE % dict(w=W, h=H, label=label, head=head, raw=src))
            target = out / name
            try:
                subprocess.run(
                    [
                        CHROME, "--headless=new", "--disable-gpu", "--hide-scrollbars",
                        "--no-first-run", f"--user-data-dir={work}/profile",
                        "--allow-file-access-from-files", "--virtual-time-budget=8000",
                        "--force-device-scale-factor=1", f"--window-size={W},{H}",
                        f"--screenshot={target}", f"file://{html}",
                    ],
                    stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
                    timeout=40, check=False,
                )
            except subprocess.TimeoutExpired:
                pass  # Expected: Chrome has written the file and simply not exited.
            # App Store Connect rejects screenshots carrying an alpha channel.
            Image.open(target).convert("RGB").save(target)
            print(f"{name}  {Image.open(target).size}")
    finally:
        shutil.rmtree(work, ignore_errors=True)


if __name__ == "__main__":
    main()
