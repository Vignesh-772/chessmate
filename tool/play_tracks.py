#!/usr/bin/env python3
"""Lists the Play tracks an app actually has, and checks one exists.

    tool/play_tracks.py <service-account.json> <package> [track]

The Play Console shows a track's *display* name ("Beta users") and, in the URL,
an internal numeric id. The upload API wants neither — it wants the track's API
name, which the Console never puts on screen. The only place that name exists is
edits.tracks.list, so a release workflow that takes a track by name has to ask
the API what the valid answers are rather than trust a hand-typed string.

With no track argument this just prints what exists. With one, it exits non-zero
if that track is not among them, so a typo fails before a 90 MB upload rather
than after it — and the error carries the list of names that would have worked.
"""

import base64
import json
import sys
import time
import urllib.error
import urllib.parse
import urllib.request

from cryptography.hazmat.primitives import hashes, serialization
from cryptography.hazmat.primitives.asymmetric import padding

BASE = "https://androidpublisher.googleapis.com/androidpublisher/v3/applications"


def _b64(raw: bytes) -> str:
    return base64.urlsafe_b64encode(raw).rstrip(b"=").decode()


def access_token(sa: dict) -> str:
    """Self-signed JWT bearer flow (RFC 7523) — all a service account needs."""
    now = int(time.time())
    header = _b64(json.dumps({"alg": "RS256", "typ": "JWT"}).encode())
    claims = _b64(
        json.dumps(
            {
                "iss": sa["client_email"],
                "scope": "https://www.googleapis.com/auth/androidpublisher",
                "aud": sa["token_uri"],
                "iat": now,
                "exp": now + 3600,
            }
        ).encode()
    )
    key = serialization.load_pem_private_key(sa["private_key"].encode(), password=None)
    sig = _b64(key.sign(f"{header}.{claims}".encode(), padding.PKCS1v15(), hashes.SHA256()))

    body = urllib.parse.urlencode(
        {
            "grant_type": "urn:ietf:params:oauth:grant-type:jwt-bearer",
            "assertion": f"{header}.{claims}.{sig}",
        }
    ).encode()
    with urllib.request.urlopen(urllib.request.Request(sa["token_uri"], data=body)) as r:
        return json.load(r)["access_token"]


def _call(method: str, url: str, token: str, body=None):
    headers = {"Authorization": f"Bearer {token}"}
    data = None
    if body is not None:
        headers["Content-Type"] = "application/json"
        data = json.dumps(body).encode()
    req = urllib.request.Request(url, data=data, headers=headers, method=method)
    try:
        with urllib.request.urlopen(req) as r:
            raw = r.read()
            return json.loads(raw) if raw else {}
    except urllib.error.HTTPError as e:
        print(f"HTTP {e.code} on {method} {url}\n{e.read().decode(errors='replace')}", file=sys.stderr)
        raise SystemExit(1)


def main() -> None:
    sa_path, package = sys.argv[1], sys.argv[2]
    wanted = sys.argv[3] if len(sys.argv) > 3 else None

    sa = json.load(open(sa_path))
    token = access_token(sa)

    # Listing tracks needs an edit to hang off, even though nothing is changed.
    # It is abandoned implicitly: an edit that is never committed expires.
    edit = _call("POST", f"{BASE}/{package}/edits", token, body={})
    # TracksListResponse nests the array under "tracks"; each element's own
    # "track" field is the API name. Reading the singular here returns nothing
    # and looks exactly like an app with no tracks.
    resp = _call("GET", f"{BASE}/{package}/edits/{edit['id']}/tracks", token)
    tracks = resp.get("tracks", [])

    print(f"tracks on {package}:")
    for t in tracks:
        releases = t.get("releases", [])
        summary = ", ".join(
            f"{r.get('status')} {r.get('versionCodes', ['-'])}" for r in releases
        ) or "no releases"
        print(f"  {t['track']:<24} {summary}")

    if wanted is None:
        return

    names = [t["track"] for t in tracks]
    if wanted not in names:
        print(
            f"\n::error::no track named '{wanted}' — valid names are: {', '.join(names)}",
            file=sys.stderr,
        )
        raise SystemExit(1)
    print(f"\ntrack '{wanted}' exists")


if __name__ == "__main__":
    main()
