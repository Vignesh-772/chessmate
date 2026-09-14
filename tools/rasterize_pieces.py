#!/usr/bin/env python3
"""Rasterise the classic piece SVGs into app/assets/pieces/classic/.

The sources are Colin M.L. Burnett's CC BY-SA 3.0 set from Wikimedia Commons
(tools/pieces/classic/Chess_<piece><colour>t45.svg). They are the inputs; the
PNGs the app ships are generated from them, never hand-edited.

Rendering goes through headless Chrome rather than an SVG library because
that is the one rasteriser every Mac already has. Two things about it are
not obvious:

  * The SVGs declare width="45" height="45" and no viewBox, so setting a CSS
    size does nothing — the art stays at 45px in the corner of the canvas.
    The root tag is rewritten to a viewBox before rendering.
  * Chrome writes the screenshot and then does not exit, so each render runs
    under an alarm and a non-zero exit is expected.

Usage: python3 tools/rasterize_pieces.py   (from the repository root)
"""
import os
import re
import shutil
import subprocess
import sys
import tempfile

CHROME = "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome"
SIZE = 300
ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
SRC = os.path.join(ROOT, "tools", "pieces", "classic")
OUT = os.path.join(ROOT, "app", "assets", "pieces", "classic")
ROLES = {"k": "king", "q": "queen", "r": "rook", "b": "bishop", "n": "knight", "p": "pawn"}
SIDES = {"l": "light", "d": "dark"}


def page_for(svg_path):
    s = open(svg_path).read()
    s = re.sub(r"^<\?xml[^>]*>\s*", "", s)

    def fix(m):
        tag = re.sub(r'\s(width|height)="[^"]*"', "", m.group(0))
        if "viewBox" not in tag:
            tag = tag.replace("<svg", '<svg viewBox="0 0 45 45"', 1)
        return tag.replace("<svg", f'<svg width="{SIZE}" height="{SIZE}"', 1)

    s = re.sub(r"<svg[^>]*>", fix, s, count=1)
    return (
        "<!doctype html><html><head><style>html,body{margin:0;padding:0;"
        "background:transparent;overflow:hidden}svg{display:block}</style>"
        f"</head><body>{s}</body></html>"
    )


def main():
    if not os.path.exists(CHROME):
        sys.exit(f"Chrome not found at {CHROME}")
    os.makedirs(OUT, exist_ok=True)
    work = tempfile.mkdtemp(prefix="pieces-")
    try:
        for role, role_name in ROLES.items():
            for side, side_name in SIDES.items():
                html = os.path.join(work, f"{role}{side}.html")
                with open(html, "w") as f:
                    f.write(page_for(os.path.join(SRC, f"Chess_{role}{side}t45.svg")))
                target = os.path.join(OUT, f"{side_name}_{role_name}.png")
                _render(work, role, side, html, target)
                if not os.path.exists(target):
                    sys.exit(f"no output for {target}")
                print("wrote", os.path.relpath(target, ROOT))
    finally:
        shutil.rmtree(work, ignore_errors=True)


def _render(work, role, side, html, target):
    try:
        subprocess.run(
            [
                CHROME, "--headless=new", "--disable-gpu", "--hide-scrollbars",
                "--no-first-run", f"--user-data-dir={work}/profile-{role}{side}",
                "--force-device-scale-factor=1", f"--window-size={SIZE},{SIZE}",
                "--default-background-color=00000000",
                f"--screenshot={target}", f"file://{html}",
            ],
            stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
            timeout=25, check=False,
        )
    except subprocess.TimeoutExpired:
        pass  # Expected: Chrome has written the file and simply not exited.


if __name__ == "__main__":
    main()
