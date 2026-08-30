# Turning Google sign-in on

The code is written, tested and switched off. `AuthClient.signInWithGoogle`
posts an identity token to `/v1/auth/exchange`, the server checks it against
Google's own published keys, and `Verifiers.google` is `None` until this
deployment is given client ids. Everything below is what turns it on.

Nothing in `app/lib/` or `crates/` has to change.

## What is actually missing

Both generated config files are already in the repo and both are missing the
same thing:

| File | Has | Missing |
|---|---|---|
| `app/android/app/google-services.json` | project + API key | no `oauth_client` entries |
| `app/ios/Runner/GoogleService-Info.plist` | project + app id | no `CLIENT_ID` |

That is not a bug in the files. It is what they look like when the project has
no OAuth clients, and no OAuth clients exist because no signing certificate has
been registered. Creating the clients is step 1; re-downloading the files is
step 4.

## The one thing that trips everybody

A Google id token is minted **for** a client id, and which one depends on the
platform:

- **Android** mints it for the **Web** client id — the value the app passes as
  `serverClientId`. Not the Android client id. The Android client exists only so
  Google will trust the calling app at all.
- **iOS** mints it for the **iOS** client id.

So the server has to accept *both*, which is why `GOOGLE_CLIENT_IDS` is a list
and `OidcVerifier::google` takes a `Vec`. Configuring one is the mistake that
makes sign-in work on one platform and fail on the other with `WrongAudience` —
and nothing in the failure names the audience.

## 1. Create the OAuth clients

Google Cloud console → **APIs & Services → Credentials**, in project
`chessmate-35e7d`. Configure the OAuth consent screen first if it asks; External,
and it can stay in Testing while only your own accounts sign in.

Create three clients:

| Type | What to enter | Used for |
|---|---|---|
| **Web application** | any name; no redirect URIs needed | the `serverClientId`, and the audience of every Android token |
| **Android** | package `in.vickapp.chessmate` + a SHA-1 (see below) | making Google trust the app |
| **iOS** | bundle id `in.vickapp.chessmate` | the audience of every iOS token |

## 2. Register every SHA-1 that will ever sign the app

The Android client is matched on package name *and* certificate fingerprint, so
one client is needed per certificate. There are three, and the third is the one
that gets forgotten:

```sh
# 1. Debug — for `flutter run` on your own machine.
keytool -list -v -keystore ~/.android/debug.keystore \
  -alias androiddebugkey -storepass android -keypass android | grep SHA1

# 2. Upload key — for local `flutter build apk --release` and CI artifacts.
#    storeFile is whatever app/android/key.properties points at.
keytool -list -v -keystore /path/to/upload.jks -alias <keyAlias> | grep SHA1
```

**3. The Play app signing key.** Play Console → your app → **Test and release →
Setup → App signing** → *App signing key certificate* → copy the SHA-1.

This third one is not optional and not interchangeable with the upload key.
`.github/workflows/release-play.yml` uploads an `.aab`, which means Play
re-signs the app with **its own** key before serving it. Register only the
upload key and sign-in works perfectly for you, works in CI artifacts, and fails
for every single person who installs from Play — with `misconfigured`, which
this app renders as "Google sign-in isn't set up". Nothing about that failure
mentions signing.

Add each SHA-1 as a separate Android OAuth client, or add all three as
fingerprints on the Firebase Android app (Firebase console → Project settings →
Your apps → Android → **Add fingerprint**), which creates the clients for you.

## 3. Point the server at the client ids

```sh
GOOGLE_CLIENT_IDS=<web-client-id>.apps.googleusercontent.com,<ios-client-id>.apps.googleusercontent.com
```

Comma-separated, and the **web** one must be in the list or Android cannot sign
in at all. Unset, the server logs `GOOGLE_CLIENT_IDS not set — Google sign-in is
disabled` and `/v1/auth/exchange` answers `unknown_provider` for `google`,
which is the honest answer rather than a token rejection.

On boot the server fetches Google's signing keys and logs
`Google sign-in enabled` with the key count. If Google is unreachable at that
moment it starts anyway with an empty key set and logs an error — the same
reasoning as the lazy database pool, since "the server is up" and "Google is
reachable" are separate questions and offline play depends on neither.

**The keys are refreshed hourly, and that is load-bearing.** Google rotates its
signing keys; a set fetched once at boot works for days and then starts
rejecting every real token with `UnknownKey`, with no deploy in between and
nothing in the logs pointing at rotation. `verifier::refresh_forever` is what
prevents it. A failed refresh keeps the keys already held rather than clearing
them.

## 4. Point the app at the web client id

```sh
flutter build appbundle --release \
  --dart-define=CHESSMATE_API=https://api.chessmate.vickyapp.in \
  --dart-define=CHESSMATE_GOOGLE_SERVER_CLIENT_ID=<web-client-id>.apps.googleusercontent.com
```

Without it `PluginGoogleIdentitySource.isConfigured` is false, the button
reports `misconfigured` rather than opening a chooser that could not have
succeeded, and nothing is sent to our server.

To ship it from CI, add the define to the two `flutter build` steps in
`.github/workflows/release-play.yml` alongside `CHESSMATE_API`, and set the
value as a repository variable. It is not a secret — an OAuth client id is a
public identifier — so a `vars.` entry is right and a `secrets.` one only makes
it harder to see what a build was configured with.

Then re-download both generated files, which will now contain the clients:

- Firebase console → Project settings → **google-services.json** → replace
  `app/android/app/google-services.json`
- the same for **GoogleService-Info.plist** → `app/ios/Runner/`

## 5. iOS only

Two extra pieces, both of which fail silently if skipped:

1. `GoogleService-Info.plist` must be in the Runner target in Xcode, not merely
   in the folder.
2. `Info.plist` needs the reversed client id as a URL scheme, or the sign-in
   sheet opens and never comes back:

   ```xml
   <key>CFBundleURLTypes</key>
   <array>
     <dict>
       <key>CFBundleURLSchemes</key>
       <array>
         <string>com.googleusercontent.apps.<ios-client-id></string>
       </array>
     </dict>
   </array>
   ```

   That string is `REVERSED_CLIENT_ID` from the re-downloaded plist.

Remember `flutter config --no-enable-swift-package-manager` still applies — see
`CLAUDE.md`. Without it the pod installs, is never linked, and the app builds
successfully with no engine in it.

## What good and bad look like

| Symptom | Cause |
|---|---|
| "Google sign-in isn't set up" on every device | `CHESSMATE_GOOGLE_SERVER_CLIENT_ID` not passed to the build |
| Works in debug, fails for everyone on Play | Play app signing key SHA-1 not registered (step 2) |
| Works on Android, fails on iOS (or the reverse) | only one client id in `GOOGLE_CLIENT_IDS` |
| Server answers `unknown_provider` | `GOOGLE_CLIENT_IDS` unset on the server |
| Server answers `bad_identity` with `UnknownKey`, suddenly, days after a good deploy | key rotation — check the refresher is running |
| Sheet opens, signs in, no token comes back | `serverClientId` missing; the SDK authenticates happily without one |

## What this does not do

Play Games sign-in is still not implemented. `LinkAccount` names `play_games` as
a provider and the README claims the identity code is written, but
`Verifiers::verify` has no `play_games` branch — and it could not simply reuse
this one: Play Games issues a one-time server auth code, not an id token, so
verifying it means exchanging the code for an access token and calling the Games
API rather than checking a signature. That is a different shape of verifier and
would make `Verifiers::verify` async.
