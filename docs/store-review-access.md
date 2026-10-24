# Getting a store reviewer into the app

`api.chessmate.vickyapp.in` · Play Console → App content → **App access**

Online play needs an account, so a reviewer who cannot sign in sees roughly
half the app and rejects the submission. Players sign in with Google, and on
iOS with Apple beside it because App Review requires that (guideline 4.8).
Otherwise one door, deliberately: two is how somebody signs in with one and is
then asked on their own profile to connect the other. An account linked to
either is never offered the other.

Google is the wrong door for a reviewer. They run the app on a device we do not
control, often with no Google account signed in and no way to add ours, and a
Google sign-in sheet that lands on an empty account chooser is a dead end with
nothing on screen to explain it.

So email sign-in still exists, in exactly one place: the diagnostics screen
behind the version tap.

## What to put in App access

Choose **All functionality requires special access**, then:

| Field | Value |
| --- | --- |
| Username | `play-review@vickyapp.in` |
| Password | in the release runbook, not here |

Instructions:

> The app opens straight into offline play, which needs no account. To reach
> online play:
>
> 1. Tap the gear icon, top right.
> 2. Tap **About ChessMate**.
> 3. Tap the version number (**1.0.0 (63)**) seven times. A countdown appears
>    after the third tap.
> 4. Scroll to the bottom of the Diagnostics screen and tap
>    **Sign in with email**.
> 5. Enter the email and password above.
>
> Everything is then available: rated games, private rooms, arenas, the
> leaderboard and account deletion (Settings → Delete account).

Keep step 3's version string in step with the build being reviewed.

## Why it is behind a tap gate rather than a button

The screen it lives on already exists and is already reached this way, so this
adds a section rather than a route. Putting it on About instead would undo the
thing the Google-only flow is for: a player who has just signed in with Google
must never then be shown a second way to sign in.

## What this is not

It is **not** an authentication bypass, and it must not become one.

- It posts to `POST /v1/auth/email/sign-in`, which the server has always
  exposed and which is unchanged.
- The server verifies the password with Argon2id exactly as before. The client
  is not trusted with anything.
- There is no hardcoded credential, no special-cased account, and no privilege
  attached to arriving this way. An account with no email linked cannot use it.
- Hiding the button changes who finds it, not what it permits. The endpoint is
  reachable with `curl` whether or not any UI points at it — which is precisely
  why an unadvertised button is safe, and why inventing a privileged path
  instead would not have been.

The review account is a throwaway: no games, no rating, nothing attached to a
real person. Treat its password as public the day it goes into the Console —
reviewers reuse and pass these around, and that is fine for an account whose
only purpose is to be handed out.

## When the review is over

Nothing needs undoing. If you would rather the account could not be used at
all, delete it from inside the app (Settings → Delete account) or with
`DELETE /v1/me`, and put a fresh one in the Console for the next submission.

## The review account is a test account

`play-review@vickyapp.in` is marked `is_test` in the database (migration
`0009_test_accounts.sql`). Everything it creates — arenas, private rooms — is
visible only to other test accounts.

That exists because a reviewer has to *create* an arena and a room to check
those features work, and both are things other people can see and join. Without
the flag a review session leaves an arena called "test" at the top of the list
for every real player, and a room somebody can stumble into. The reviewer cannot
be asked to tidy up after themselves, and deleting rows behind them is worse.

It grants nothing. A test account cannot see more, do more, or reach anything a
normal account cannot; the flag only ever *removes* its output from other
people's view.

To mark an account:

```sql
update users set is_test = true
where id in (
  select user_id from identities
  where provider = 'email' and lower(subject) = 'play-review@vickyapp.in'
);
```

Re-run it if you ever recreate the review account — the flag lives on the user
row, so a new account starts without it.
