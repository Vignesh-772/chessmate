#!/usr/bin/env python3
"""Publishes the config template to Remote Config's SERVER namespace.

    tool/publish_server_config.py infra/remoteconfig/remoteconfig.template.json
    tool/publish_server_config.py --project carrom-guys infra/carrom/remoteconfig.template.json

`--project` names the Firebase project; it defaults to ChessMate's. Each app on
the platform server has its own project and its own template (ADR 0011), so
Carrom Guys publishes to `carrom-guys`.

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

import argparse
import json
import subprocess
import sys
import urllib.error
import urllib.request

DEFAULT_PROJECT = "chessmate-35e7d"


def url(project: str) -> str:
    return (
        "https://firebaseremoteconfig.googleapis.com/v1/projects/"
        f"{project}/namespaces/firebase-server/remoteConfig"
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
    parser = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    parser.add_argument("template", help="the template JSON to publish")
    parser.add_argument(
        "--project",
        default=DEFAULT_PROJECT,
        help=f"Firebase project id (default {DEFAULT_PROJECT}; Carrom Guys is carrom-guys)",
    )
    args = parser.parse_args()
    project = args.project

    with open(args.template) as f:
        template = json.load(f)
    access = token()

    request = urllib.request.Request(
        url(project),
        data=json.dumps(template).encode(),
        method="PUT",
        headers={
            "Authorization": f"Bearer {access}",
            # A user credential carries no project of its own, and this API
            # bills against one. Without this header the call is refused 403
            # with a message about Application Default Credentials that reads
            # like an auth failure and is not one.
            "x-goog-user-project": project,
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
          f"to {project}'s server namespace, version {version.get('versionNumber')}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
