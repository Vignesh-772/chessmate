import 'package:flutter/material.dart';

import '../../core/auth/apple_identity.dart';
import '../../core/auth/auth_client.dart';
import '../../core/auth/google_identity.dart';
import 'age_gate_sheet.dart';

/// How a sign-in attempt ended.
enum SignInOutcome { signedIn, cancelled, failed }

/// Makes sure there is a signed-in account before doing something that needs
/// one, asking whatever it has to ask along the way.
///
/// The old path called `signInAsGuest(AgeBracket.adult)` with the bracket
/// hardcoded, which meant the age gate the server enforces was never actually
/// asked and every account claimed to be an adult. This is where it gets asked.
Future<SignInOutcome> ensureSignedIn(
  BuildContext context,
  AuthClient auth, {
  GoogleIdentitySource? google,
  AppleIdentitySource? apple,
}) async {
  if (auth.isSignedIn) return SignInOutcome.signedIn;
  if (await auth.restore()) return SignInOutcome.signedIn;
  if (!context.mounted) return SignInOutcome.cancelled;

  // Anybody who has played before and linked an email or a Google account is
  // signing back IN, not starting over. Asking their age again would be both
  // odd and dangerous: it is the answer that governs whether they may use
  // voice, and it must not be re-answerable on a new phone.
  final appleSource = apple ?? const PluginAppleIdentitySource();
  final offerApple = await appleSource.isAvailable;
  if (!context.mounted) return SignInOutcome.cancelled;

  final choice = await AgeGateSheet.show(context, offerApple: offerApple);
  if (choice == null) return SignInOutcome.cancelled;
  if (!context.mounted) return SignInOutcome.cancelled;

  switch (choice.route) {
    case AgeGateRoute.google:
      final outcome = await _signInWithGoogle(context, auth, google);
      // Only a network failure is worth the retry sheet. Everything else about
      // Google has already been explained by the sheet that handled it.
      if (outcome != null) return outcome;

    case AgeGateRoute.apple:
      final outcome = await _signInWithApple(context, auth, appleSource);
      if (outcome != null) return outcome;

    case AgeGateRoute.guest:
      if (await auth.signInAsGuest(choice.bracket!)) {
        return SignInOutcome.signedIn;
      }
  }

  if (!context.mounted) return SignInOutcome.failed;
  final retry = await ConnectionProblem.show(context, auth);
  if (retry && context.mounted) {
    return ensureSignedIn(context, auth, google: google, apple: apple);
  }
  return SignInOutcome.failed;
}

/// The Google half of [ensureSignedIn].
///
/// Returns null when the caller should fall through to the shared problem
/// sheet, which reads `auth.lastError` and so explains a rejection in the
/// server's own words — "that token was minted for the wrong client", say —
/// rather than leaving somebody looking at an unchanged screen.
///
/// A non-null outcome means there is nothing left to say: they backed out, or
/// they have already been shown a sheet that said it.
Future<SignInOutcome?> _signInWithGoogle(
  BuildContext context,
  AuthClient auth,
  GoogleIdentitySource? source,
) async {
  final google = source ?? PluginGoogleIdentitySource();
  final attempt = await google.signIn();

  final idToken = attempt.idToken;
  if (idToken == null) {
    // Backing out of the account chooser is a decision, not a failure. Saying
    // anything at all here would nag somebody for changing their mind.
    if (attempt.trouble == GoogleTrouble.cancelled) {
      return SignInOutcome.cancelled;
    }
    if (!context.mounted) return SignInOutcome.failed;
    await GoogleProblem.show(context, attempt.trouble ?? GoogleTrouble.failed);
    return SignInOutcome.failed;
  }

  // No bracket on the first attempt: the server knows whether it has seen this
  // identity before, and it is the only thing that does.
  if (await auth.signInWithGoogle(idToken)) return SignInOutcome.signedIn;

  if (auth.lastFailure != AuthFailure.ageBracketRequired) {
    // Null both ways, so the shared sheet explains it.
    //
    // This returned `SignInOutcome.failed` for a rejection, and failed is a
    // value the callers act on without ever showing anything — so Google
    // handed back a token, the server said exactly what was wrong with it, and
    // the app dropped the message and left the screen untouched. Picking an
    // account and having nothing at all happen is the single least debuggable
    // thing this flow could do, and it is what it did.
    return null;
  }

  // First sight of this identity, so the age gate has to be answered before the
  // account can exist. Asked once, here, and never again for this account.
  if (!context.mounted) return SignInOutcome.cancelled;
  final bracket = await AgeGateSheet.showBracket(context);
  if (bracket == null) return SignInOutcome.cancelled;

  if (await auth.signInWithGoogle(idToken, bracket: bracket)) {
    return SignInOutcome.signedIn;
  }
  return null;
}

/// The Apple half of [ensureSignedIn], with the same contract as
/// [_signInWithGoogle]: null means the shared problem sheet should explain.
Future<SignInOutcome?> _signInWithApple(
  BuildContext context,
  AuthClient auth,
  AppleIdentitySource apple,
) async {
  final attempt = await apple.signIn();

  final idToken = attempt.idToken;
  if (idToken == null) {
    // Apple's own sheet has already said whatever there was to say, so only
    // backing out is answered with silence here.
    return attempt.cancelled ? SignInOutcome.cancelled : null;
  }

  if (await auth.signInWithApple(idToken, displayName: attempt.displayName)) {
    return SignInOutcome.signedIn;
  }
  if (auth.lastFailure != AuthFailure.ageBracketRequired) return null;

  if (!context.mounted) return SignInOutcome.cancelled;
  final bracket = await AgeGateSheet.showBracket(context);
  if (bracket == null) return SignInOutcome.cancelled;

  if (await auth.signInWithApple(
    idToken,
    bracket: bracket,
    displayName: attempt.displayName,
  )) {
    return SignInOutcome.signedIn;
  }
  return null;
}

/// Says why Google sign-in did not work, in terms of what the player can do.
class GoogleProblem extends StatelessWidget {
  const GoogleProblem({super.key, required this.trouble});

  final GoogleTrouble trouble;

  static Future<void> show(BuildContext context, GoogleTrouble trouble) =>
      showModalBottomSheet<void>(
        context: context,
        showDragHandle: true,
        builder: (_) => GoogleProblem(trouble: trouble),
      );

  @override
  Widget build(BuildContext context) {
    final theme = Theme.of(context);

    // A misconfigured build is our fault and there is nothing useful to ask
    // somebody to do about it, so it says so plainly rather than sending them
    // to check their own settings.
    final (title, detail) = switch (trouble) {
      GoogleTrouble.misconfigured || GoogleTrouble.noToken => (
        'Google sign-in isn\'t set up',
        'This build of ChessMate can\'t use Google sign-in. Everything else '
            'works — you can play as a guest, and link an account later.',
      ),
      GoogleTrouble.unavailable => (
        'Google isn\'t available here',
        'This device has no Google Play services, or they need updating. You '
            'can still play as a guest.',
      ),
      _ => (
        'Couldn\'t sign in with Google',
        'Something went wrong talking to Google. Trying again often works.',
      ),
    };

    return SafeArea(
      child: Padding(
        padding: const EdgeInsets.fromLTRB(24, 4, 24, 28),
        child: Column(
          mainAxisSize: MainAxisSize.min,
          crossAxisAlignment: CrossAxisAlignment.start,
          children: [
            Text(
              title,
              style: theme.textTheme.headlineSmall?.copyWith(
                fontWeight: FontWeight.w700,
              ),
            ),
            const SizedBox(height: 8),
            Text(
              detail,
              style: theme.textTheme.bodyMedium?.copyWith(
                color: theme.colorScheme.onSurfaceVariant,
              ),
            ),
            const SizedBox(height: 22),
            SizedBox(
              width: double.infinity,
              child: FilledButton(
                onPressed: () => Navigator.of(context).pop(),
                child: const Text('Close'),
              ),
            ),
          ],
        ),
      ),
    );
  }
}

/// Explains why something did not work, and offers the next step if there is
/// one.
///
/// A SnackBar was wrong for this: it disappears before it can be read, offers
/// nothing to do, and gives a network failure the same weight as a saved
/// setting.
class ConnectionProblem extends StatelessWidget {
  const ConnectionProblem({super.key, required this.auth});

  final AuthClient auth;

  /// Resolves true if the player wants to try again.
  static Future<bool> show(BuildContext context, AuthClient auth) async =>
      await showModalBottomSheet<bool>(
        context: context,
        showDragHandle: true,
        builder: (_) => ConnectionProblem(auth: auth),
      ) ??
      false;

  @override
  Widget build(BuildContext context) {
    final theme = Theme.of(context);
    final unreachable = auth.lastFailure == AuthFailure.unreachable;

    return SafeArea(
      child: Padding(
        padding: const EdgeInsets.fromLTRB(24, 4, 24, 28),
        child: Column(
          mainAxisSize: MainAxisSize.min,
          crossAxisAlignment: CrossAxisAlignment.start,
          children: [
            Text(
              unreachable ? 'Can\'t reach ChessMate' : 'Couldn\'t sign you in',
              style: theme.textTheme.headlineSmall
                  ?.copyWith(fontWeight: FontWeight.w700),
            ),
            const SizedBox(height: 8),
            Text(
              unreachable
                  // Says what still works. An error that only reports failure
                  // leaves somebody staring at a dead end they could have
                  // walked around.
                  ? 'Online play needs a connection. Everything else — the eight '
                      'levels, puzzles, saved games and review — works offline.'
                  : auth.lastError ?? 'Something went wrong at our end.',
              style: theme.textTheme.bodyMedium
                  ?.copyWith(color: theme.colorScheme.onSurfaceVariant),
            ),
            const SizedBox(height: 22),
            Row(
              children: [
                if (auth.canRetry) ...[
                  Expanded(
                    child: FilledButton(
                      onPressed: () => Navigator.of(context).pop(true),
                      child: const Text('Try again'),
                    ),
                  ),
                  const SizedBox(width: 10),
                ],
                Expanded(
                  child: OutlinedButton(
                    onPressed: () => Navigator.of(context).pop(false),
                    child: Text(auth.canRetry ? 'Play offline' : 'Close'),
                  ),
                ),
              ],
            ),
          ],
        ),
      ),
    );
  }
}
