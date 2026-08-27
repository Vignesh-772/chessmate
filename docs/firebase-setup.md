# Turning Firebase on

Crashlytics, push and Remote Config are all written and all switched off. The
app is fully playable without a Firebase project, and that is deliberate: an
offline chess game whose board depends on an analytics SDK having initialised
is a badly built chess game. Everything below is what turns them on.

Nothing in `lib/` has to change.

## 1. Create the project

Create a Firebase project, then add an **Android** app (`com.chessmate.app`)
and an **iOS** app with the same bundle id as `ios/Runner`.

## 2. Generate the options

```sh
dart pub global activate flutterfire_cli
cd app && flutterfire configure
```

This **overwrites `app/lib/core/firebase/firebase_options.dart`** with the real
keys. That file currently returns `null` from `maybeCurrent`, which is what
keeps every service dormant; the generated version returns real options and
everything starts working on the next launch.

The API keys it writes are not secrets in the usual sense — an API key in a
mobile app is a project identifier, and access is controlled by Firebase
security rules rather than by keeping it hidden. They are absent rather than
invented because a *wrong* key produces a client talking to nothing, which is
much harder to diagnose than an obviously missing one.

## 3. Android

`flutterfire configure` writes `android/app/google-services.json`. Then apply
the Gradle plugin in `android/app/build.gradle.kts`:

```kotlin
plugins {
    id("com.google.gms.google-services")
    // Crashlytics only:
    id("com.google.firebase.crashlytics")
}
```

and in `android/settings.gradle.kts`:

```kotlin
id("com.google.gms.google-services") version "4.4.2" apply false
id("com.google.firebase.crashlytics") version "3.0.2" apply false
```

Until that plugin is applied the app still builds and runs — verified — it
simply has no Firebase in it.

## 4. iOS

`flutterfire configure` writes `ios/Runner/GoogleService-Info.plist`. Add it to
the Runner target in Xcode, then enable **Push Notifications** and
**Background Modes → Remote notifications** under Signing & Capabilities, and
upload an APNs key in the Firebase console.

`NSMicrophoneUsageDescription` is already in `Info.plist` — iOS terminates the
app outright the first time it asks for the microphone without one, which
reads as a crash rather than a permissions problem.

## What each one is for

**Crashlytics** is off in debug builds. Local stack traces are more useful than
a dashboard, and filling the dashboard with a developer's own crashes hides the
real ones. It is tied to the account's **public id** rather than its UUID,
because the public id is the one that appears in support conversations.

**Push** is asked for when somebody joins an arena that has not started — the
one moment where being told later is obviously useful. Asking on first launch
is how you get notifications refused for good. Tokens are registered against
the account, not the install, so a phone handed on stops receiving the previous
owner's notifications. `POST /v1/push/register` and `/v1/push/forget`.

**Remote Config** deliberately does **not** carry what `/v1/app-config`
carries. The server owns the minimum supported build, maintenance mode and the
difficulty ladder, because those are kill-switches and a kill-switch with two
sources of truth is a kill-switch nobody trusts. Remote Config is for the
softer client-only choices — whether to nudge somebody towards the tutorial,
whether a new screen is on — where being an hour stale costs nothing.

## Serving the whole configuration from Remote Config

The server can read its entire `/v1/app-config` document from Remote Config
instead of Postgres, which is what makes the console the place you turn things
on and off. See ADR 0009 for the reasoning and the parameter table.

1. **Service account.** Firebase console → Project settings → Service accounts
   → Generate new private key. Put the JSON on the server (not in the repo) and
   point `FIREBASE_SERVICE_ACCOUNT_FILE` at it. A file rather than an inline
   variable keeps a multi-line private key out of the process environment,
   where anything that dumps `environ` would pick it up.

2. **Set the parameters** in Remote Config. One boolean `flag_<feature>` per
   feature, plus the JSON values in the ADR's table. Anything you do not set
   falls back to the compiled-in default, and any flag you do not set is ON.

3. **Switch the source:**

   ```sh
   CONFIG_SOURCE=firebase
   CONFIG_TTL_SECONDS=60          # optional; 60 is the default
   FIREBASE_SERVICE_ACCOUNT_FILE=/opt/chessmate/service-account.json
   ```

   The startup log says which source is live. `CONFIG_SOURCE=firebase` with no
   usable service account falls back to Postgres and logs an error rather than
   starting a server that cannot read its own configuration.

**On cost.** Remote Config is metered per fetch, and a flag is checked on
nearly every request this server handles. The `ConfigService` cache is what
makes that one fetch a minute for the whole server rather than one per request.
Do not remove it, and think twice before setting `CONFIG_TTL_SECONDS` very low.

The app itself defaults to reading `/v1/app-config` rather than Remote Config
directly, for the same reason: one server-side fetch serves every install.
`--dart-define=CHESSMATE_CONFIG_SOURCE=firebase` swaps it, at a fetch per
install per interval, and buys one thing — the app keeps working to a fresh
configuration when our server is unreachable.
