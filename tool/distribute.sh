#!/usr/bin/env bash
# Builds a release and sends it to Firebase App Distribution.
#
#   tool/distribute.sh [group]        # defaults to beta-group
#
# Versioning, and why it is arranged this way:
#
#   * The version NAME comes from pubspec.yaml. It is the thing a person is
#     told, it changes when you decide it does, and it lives in the file the
#     rest of the project already reads.
#
#   * The build NUMBER is the commit count. It has to rise on every upload or
#     testers keep installing the one they already have, and a number somebody
#     bumps by hand is a number somebody forgets to bump. The commit count
#     rises on its own, never repeats, and points at exactly the code in the
#     build — `git show $(git rev-list --all --count)` is not a lookup anybody
#     has to be taught.
#
#   * Each upload is tagged, so a bug report quoting "1.0.0 (34)" can be
#     checked out.
#
# Needs the Firebase CLI authenticated: `firebase login`, once per machine.
# In CI use a service account instead:
#   export GOOGLE_APPLICATION_CREDENTIALS=/path/to/service-account.json
set -euo pipefail

GROUP="${1:-beta-group}"
APP_ID="1:336206871995:android:e5261829886e895ddf589e"
API="${CHESSMATE_API:-https://api.chessmate.vickyapp.in}"
ROOT="$(cd "$(dirname "$0")/.." && pwd)"

if [ -n "$(git -C "$ROOT" status --porcelain)" ]; then
  echo "!! Working tree is dirty. The build number points at a commit, so an" >&2
  echo "!! uncommitted change would ship under a version that does not contain" >&2
  echo "!! it. Commit first." >&2
  exit 1
fi

cd "$ROOT/app"
NAME="$(grep '^version:' pubspec.yaml | sed 's/version: *//' | cut -d+ -f1)"
BUILD="$(git -C "$ROOT" rev-list --count HEAD)"
COMMIT="$(git -C "$ROOT" rev-parse --short HEAD)"
TAG="v$NAME+$BUILD"

echo "==> ChessMate $NAME ($BUILD) from $COMMIT"
echo "    server: $API"
echo "    group:  $GROUP"

# arm64 only. The universal APK is 95 MB and two thirds of that is native code
# for CPUs the tester's phone does not have.
flutter build apk --release --split-per-abi \
  --dart-define=CHESSMATE_API="$API" \
  --dart-define=CHESSMATE_BUILD="$BUILD" \
  --build-name="$NAME" --build-number="$BUILD"

APK="build/app/outputs/flutter-apk/app-arm64-v8a-release.apk"

NOTES="$(mktemp)"
{
  echo "ChessMate $NAME ($BUILD)"
  echo
  echo "Server: $API"
  echo "Commit: $COMMIT"
  echo
  git -C "$ROOT" log -10 --pretty='- %s'
} > "$NOTES"

echo "==> uploading $(du -h "$APK" | cut -f1)"
firebase appdistribution:distribute "$APK" \
  --app "$APP_ID" \
  --groups "$GROUP" \
  --release-notes-file "$NOTES"
rm -f "$NOTES"

# Tag last: only a build that actually shipped is worth pointing at.
if git -C "$ROOT" rev-parse "$TAG" >/dev/null 2>&1; then
  echo "==> $TAG already tagged"
else
  git -C "$ROOT" tag -a "$TAG" -m "Distributed to $GROUP"
  echo "==> tagged $TAG (push with: git push origin $TAG)"
fi
