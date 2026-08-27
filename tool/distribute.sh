#!/usr/bin/env bash
# Builds a test build and sends it to Firebase App Distribution.
#
#   tool/distribute.sh [group]
#
# Goes to the beta-group tester group by default. Pass another as $1.
#
# Needs the Firebase CLI authenticated first — `firebase login`, once per
# machine. In CI use a service account instead:
#   export GOOGLE_APPLICATION_CREDENTIALS=/path/to/service-account.json
#
# Ships the arm64 split rather than the fat APK. The universal build is 95 MB
# and two thirds of that is native code for CPUs the tester's phone does not
# have; arm64 is every Android device made in the last several years.
set -euo pipefail

GROUP="${1:-beta-group}"
APP_ID="1:336206871995:android:e5261829886e895ddf589e"
API="https://api.chessmate.vickyapp.in"
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
cd "$ROOT/app"

# The build number has to rise on every upload or testers keep installing the
# one they already have.
BUILD="${CHESSMATE_BUILD:-$(git -C "$ROOT" rev-list --count HEAD)}"
NAME="$(grep '^version:' pubspec.yaml | sed 's/version: *//' | cut -d+ -f1)"

echo "==> building $NAME+$BUILD against $API"
flutter build apk --release --split-per-abi \
  --dart-define=CHESSMATE_API="$API" \
  --dart-define=CHESSMATE_BUILD="$BUILD" \
  --build-name="$NAME" --build-number="$BUILD"

APK="build/app/outputs/flutter-apk/app-arm64-v8a-release.apk"
NOTES="$(mktemp)"
{
  echo "ChessMate $NAME (build $BUILD)"
  echo
  echo "Server: $API"
  echo
  git -C "$ROOT" log -8 --pretty='- %s'
} > "$NOTES"

echo "==> uploading $(du -h "$APK" | cut -f1) to group '$GROUP'"
firebase appdistribution:distribute "$APK" \
  --app "$APP_ID" \
  --groups "$GROUP" \
  --release-notes-file "$NOTES"

rm -f "$NOTES"
echo "==> done"
