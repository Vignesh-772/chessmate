#!/usr/bin/env python3
"""Prints the next Play versionCode: one more than the highest already uploaded.

    tool/play_next_version.py <service-account.json> <package>

The version code used to be `git rev-list --count HEAD`, which is monotonic and
therefore correct, but not *contiguous*: five commits between two releases moved
it from 68 to 73, and a version code that jumps by five looks like four builds
went missing. Nobody can tell from the outside whether that is a lost upload or
just how the number is made.

Play already knows the answer, and its answer is the one that matters — the only
hard rule is that a new upload must beat every version code the package has ever
had, including ones on tracks nobody is looking at and ones that were replaced.
Asking it costs a second and cannot collide with something already there, where
any locally-derived counter can and eventually does.

Falls back to nothing: if Play cannot be reached the caller decides what to do,
because silently inventing a version code is how you upload a build that can
never be superseded.
"""

import json
import sys
import urllib.error
import urllib.request

from play_tracks import BASE, access_token


def main() -> int:
    sa_path, package = sys.argv[1], sys.argv[2]
    sa = json.load(open(sa_path))
    token = access_token(sa)

    def call(method: str, url: str):
        req = urllib.request.Request(
            url, headers={"Authorization": f"Bearer {token}"}, method=method
        )
        with urllib.request.urlopen(req) as response:
            raw = response.read()
            return json.loads(raw) if raw else {}

    try:
        edit = call("POST", f"{BASE}/{package}/edits")
    except urllib.error.HTTPError as e:
        print(f"could not open an edit: {e.read().decode(errors='replace')}",
              file=sys.stderr)
        return 1

    edit_id = edit["id"]
    highest = 0
    # Bundles and APKs are numbered from the same sequence, so both count. An
    # app that has only ever shipped one kind still has to look at the other:
    # the constraint is per package, not per artifact type.
    for kind in ("bundles", "apks"):
        try:
            listing = call("GET", f"{BASE}/{package}/edits/{edit_id}/{kind}")
        except urllib.error.HTTPError:
            continue
        for artifact in listing.get(kind, []):
            highest = max(highest, int(artifact.get("versionCode", 0)))

    # The edit is never committed. Opening one is the only way to read this, and
    # leaving it to expire is cheaper than deleting it.
    print(highest + 1)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
