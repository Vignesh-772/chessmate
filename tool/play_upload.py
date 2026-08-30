#!/usr/bin/env python3
"""Uploads a bundle to Play without putting it on a track.

    tool/play_upload.py <service-account.json> <package> <bundle.aab>

An edit is a staging area, and a track assignment is a separate operation
inside it. Commit an edit that only uploaded a bundle and the artifact is in
Play — visible in the App Bundle Explorer, available to promote later — while no
release exists and no tester has been sent anything.

That is a different thing from a draft release, which is a release on a track
that has not been rolled out. This leaves the track untouched entirely, which is
what you want when the point is to get the artifact reviewed and keep the
decision about who sees it for later.

Prints the version code it uploaded, because that is the number every later
operation on this artifact needs.
"""

import json
import os
import sys
import urllib.error
import urllib.request

from play_tracks import BASE, access_token

UPLOAD = "https://androidpublisher.googleapis.com/upload/androidpublisher/v3/applications"


def main() -> int:
    sa_path, package, aab_path = sys.argv[1], sys.argv[2], sys.argv[3]

    if not os.path.exists(aab_path):
        print(f"no bundle at {aab_path}", file=sys.stderr)
        return 1

    sa = json.load(open(sa_path))
    token = access_token(sa)
    print(f"authenticated as {sa['client_email']}")

    def call(method, url, body=None, stream=None, length=None):
        headers = {"Authorization": f"Bearer {token}"}
        data = None
        if stream is not None:
            headers["Content-Type"] = "application/octet-stream"
            headers["Content-Length"] = str(length)
            data = stream
        elif body is not None:
            headers["Content-Type"] = "application/json"
            data = json.dumps(body).encode()
        req = urllib.request.Request(url, data=data, headers=headers, method=method)
        try:
            with urllib.request.urlopen(req) as response:
                raw = response.read()
                return json.loads(raw) if raw else {}
        except urllib.error.HTTPError as e:
            detail = e.read().decode(errors="replace")
            print(f"\nHTTP {e.code} on {method} {url}\n{detail}", file=sys.stderr)
            raise SystemExit(1)

    edit = call("POST", f"{BASE}/{package}/edits", body={})
    edit_id = edit["id"]
    print(f"edit {edit_id} opened")

    size = os.path.getsize(aab_path)
    print(f"uploading {aab_path} ({size / 1e6:.1f} MB)")
    with open(aab_path, "rb") as fh:
        bundle = call(
            "POST",
            f"{UPLOAD}/{package}/edits/{edit_id}/bundles?uploadType=media",
            stream=fh,
            length=size,
        )

    version_code = bundle["versionCode"]
    print(f"uploaded versionCode {version_code} (sha256 {bundle.get('sha256')})")

    # No tracks.update between the upload and the commit. That omission is the
    # whole point of this script.
    call("POST", f"{BASE}/{package}/edits/{edit_id}:commit")
    print(f"committed — versionCode {version_code} is in Play, on no track")

    if summary := os.environ.get("GITHUB_STEP_SUMMARY"):
        with open(summary, "a") as fh:
            fh.write(
                f"Uploaded **versionCode {version_code}** to `{package}`, "
                "not assigned to any track.\n"
            )
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
