# Play store listing — ChessMate

App name (30 max)
ChessMate: Play Chess Online          [28] — the name already on the listing

## Short description (80 max)
Play chess offline against a real engine, or online with friends. No ads.
                                                                     [73]

## Full description (4000 max)

ChessMate is a chess club that fits in your pocket and works with the wifi off.

PLAY OFFLINE
Eight levels, and each one holds its strength honestly. A weaker level plays
weaker moves rather than thinking for less time, and no level throws away a
forced mate to let you win. Add a clock if you want one, or take your time.

PLAY ONLINE
Get paired with someone near your rating at 1+0, 3+2, 5+0, 10+0 or 15+10.
Or open a private room, share the five-character code, and play a friend.
Those games are unrated, so nobody is farming anybody. Sitting together?
Scan the code instead of typing it.

Arenas run a lobby: join with a code, ready up, and play a run of games
against whoever turns up.

PUZZLES
Every puzzle is generated and checked rather than hand-written, and a position
is only kept when one move is clearly best. There is a new one each day, and
mistakes from your own games are saved as puzzles you can come back to.

REVIEW WHAT HAPPENED
Scrub the move timeline back and forth. Moves are graded on winning chances
rather than raw centipawns, so dropping 200 from a level position is called a
blunder and dropping the same 200 from a won game is not.

TALK, OR DON'T
Voice chat is there for online games. It starts switched off every time, and
players under 13 cannot turn it on.

TWO PLAYERS, ONE PHONE
Pass the phone across the table and play each other on one board.

BUILT TO BE READ
Several piece sets and board palettes, including a high-contrast board that
stays legible with every common form of colour vision deficiency.

No ads. No account needed to start playing.

Chess piece artwork by Vecteezy (vecteezy.com).

## Assets in this folder
icon-512.png                    512x512   store icon, square and unrounded
feature-graphic-1024x500.png   1024x500   feature graphic
king-brass.png                   900x900   the mark on transparent, for reuse

Both are exported from the app's own widgets by
test/store_export_test.dart, so the listing cannot drift from the launcher
icon. Regenerate with:
  flutter test test/store_export_test.dart --update-goldens --tags export

## Screenshots
screenshots/01-levels.png    1080x1920   Levels   — pick a level it actually holds
screenshots/02-offline.png   1080x1920   Offline  — a real engine, with the wifi off
screenshots/03-online.png    1080x1920   Online   — play a friend with a five-character code
screenshots/04-puzzles.png   1080x1920   Puzzles  — a new puzzle every day

Captured from the release build on an Android emulator forced to 1080x1920,
because the Pixel 9 Pro XL's native 1344x2992 is 9:20 and Play wants 9:16.
Unretouched app pixels; only the caption band is added. Raw captures kept in
raw/ so the set can be recomposed without reinstalling.

Reproduce:
  flutter build apk --release --target-platform android-arm64
  adb install -r build/app/outputs/flutter-apk/app-release.apk
  adb shell wm size 1080x1920 && adb shell wm density 420
  # ... then adb exec-out screencap -p > raw/sN.png
  adb shell wm size reset && adb shell wm density reset
