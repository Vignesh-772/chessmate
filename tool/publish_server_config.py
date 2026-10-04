#!/usr/bin/env python3
"""Publishes the config template to Remote Config's SERVER namespace.

    tool/publish_server_config.py infra/remoteconfig/remoteconfig.template.json

`firebase deploy --only remoteconfig` exists and does not do this. It writes
the **client** template — the one app SDKs fetch — and there is no flag to aim
it elsewhere. The API server reads the **server** template, under the
`firebase-server` namespace, and the two are entirely separate documents that
happen to share a console.

Getting that wrong is quiet in both directions: publish to the client template
and the server never sees the change; put a server flag there and it ships to
every install instead. Neither says anything.

Authenticates with whatever `gcloud auth print-access-token` gives, so the
person running it needs Remote Config admin on the project. The server's own
service account deliberately cannot do this — it is a reader.
"""

import json
import subprocess
import sys
import urllib.error
import urllib.request

PROJECT = "chessmate-35e7d"
URL = (
    "https://firebaseremoteconfig.googleapis.com/v1/projects/"
    f"{PROJECT}/namespaces/firebase-server/remoteConfig"
)


def token() -> str:
    out = subprocess.run(
        ["gcloud", "auth", "print-access-token"],
        capture_output=True,
        text=True,
        check=True,
    )
    return out.stdout.strip()


def main() -> int:
    template = json.load(open(sys.argv[1]))
    access = token()

    request = urllib.request.Request(
        URL,
        data=json.dumps(template).encode(),
        method="PUT",
        headers={
            "Authorization": f"Bearer {access}",
            # A user credential carries no project of its own, and this API
            # bills against one. Without this header the call is refused 403
            # with a message about Application Default Credentials that reads
            # like an auth failure and is not one.
            "x-goog-user-project": PROJECT,
            "Content-Type": "application/json; UTF-8",
            # `*` accepts whatever is there. The ETag is Remote Config's
            # optimistic-concurrency check for writes — it is the one place the
            # API uses one, and notably NOT on reads, which is why the server
            # polls unconditionally.
            "If-Match": "*",
        },
    )
    try:
        with urllib.request.urlopen(request) as response:
            body = json.loads(response.read() or b"{}")
    except urllib.error.HTTPError as e:
        print(f"HTTP {e.code}\n{e.read().decode(errors='replace')}", file=sys.stderr)
        return 1

    version = body.get("version", {})
    print(f"published {len(body.get('parameters', {}))} parameters "
          f"to the server namespace, version {version.get('versionNumber')}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
