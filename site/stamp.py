#!/usr/bin/env python3
"""Stamps a content hash onto the CSS and JS the pages reference.

    site/stamp.py && firebase deploy --only hosting

Assets are cached for an hour. Without this, an edit to styles.css is invisible
to anyone who loaded the site in the last hour — including whoever is checking
whether the edit worked, which is a confusing way to lose twenty minutes. The
query string is part of the cache key, so changing it is what makes a new file
actually arrive.

Run it before deploying. It is idempotent: unchanged files keep their stamp.
"""

import hashlib
import pathlib
import re
import sys

PUBLIC = pathlib.Path(__file__).parent / "public"

# Code, plus the images. A changed logo is exactly the case this exists for:
# the file keeps its name, so without a new stamp the old one is served from
# cache and the update looks like it did not happen.
CODE = ["styles.css", "opening.js", "delete-account.js"]


def main() -> int:
    targets = list(CODE)
    for image in sorted(PUBLIC.glob("assets/**/*.png")):
        targets.append(str(image.relative_to(PUBLIC)))

    stamps = {}
    for name in targets:
        path = PUBLIC / name
        if not path.exists():
            print(f"missing {name}", file=sys.stderr)
            return 1
        stamps[name] = hashlib.sha256(path.read_bytes()).hexdigest()[:8]

    changed = 0
    for page in sorted(PUBLIC.glob("*.html")):
        text = original = page.read_text()
        for name, digest in stamps.items():
            # Matches the reference with or without an existing stamp.
            text = re.sub(
                rf'(/{re.escape(name)})(\?v=[0-9a-f]+)?"',
                rf'\g<1>?v={digest}"',
                text,
            )
        if text != original:
            page.write_text(text)
            changed += 1
        print(f"  {page.name}")

    for name, digest in stamps.items():
        print(f"{name} -> {digest}")
    print(f"{changed} page(s) rewritten")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
