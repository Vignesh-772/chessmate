import 'package:flutter/material.dart';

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
}) async {
  if (auth.isSignedIn) return SignInOutcome.signedIn;
  if (await auth.restore()) return SignInOutcome.signedIn;
  if (!context.mounted) return SignInOutcome.cancelled;

  // Anybody who has played before and linked an email or a Google account is
  // signing back IN, not starting over. Asking their age again would be both
  // odd and dangerous: it is the answer that governs whether they may use
  // voice, and it must not be re-answerable on a new phone.
  final choice = await AgeGateSheet.show(context);
  if (choice == null) return SignInOutcome.cancelled;
  if (!context.mounted) return SignInOutcome.cancelled;

  switch (choice.route) {
    case AgeGateRoute.email:
      if (!context.mounted) return SignInOutcome.cancelled;
      final credentials = await EmailSignInSheet.show(context);
      if (credentials == null) return SignInOutcome.cancelled;
      if (await auth.signInWithEmail(credentials.email, credentials.password)) {
        return SignInOutcome.signedIn;
      }

    case AgeGateRoute.google:
      final outcome = await _signInWithGoogle(context, auth, google);
      // Only a network failure is worth the retry sheet. Everything else about
      // Google has already been explained by the sheet that handled it.
      if (outcome != null) return outcome;

    case AgeGateRoute.guest:
      if (await auth.signInAsGuest(choice.bracket!)) {
        return SignInOutcome.signedIn;
      }
  }

  if (!context.mounted) return SignInOutcome.failed;
  final retry = await ConnectionProblem.show(context, auth);
  if (retry && context.mounted) {
    return ensureSignedIn(context, auth, google: google);
  }
  return SignInOutcome.failed;
}

/// The Google half of [ensureSignedIn].
///
/// Returns null — and only null — when the caller should fall through to the
/// shared "could not reach ChessMate" retry, which is the one failure Google
/// and the other routes have in common.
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
    return auth.lastFailure == AuthFailure.unreachable
        ? null
        : SignInOutcome.failed;
  }

  // First sight of this identity, so the age gate has to be answered before the
  // account can exist. Asked once, here, and never again for this account.
  if (!context.mounted) return SignInOutcome.cancelled;
  final bracket = await AgeGateSheet.showBracket(context);
  if (bracket == null) return SignInOutcome.cancelled;

  if (await auth.signInWithGoogle(idToken, bracket: bracket)) {
    return SignInOutcome.signedIn;
  }
  return auth.lastFailure == AuthFailure.unreachable
      ? null
      : SignInOutcome.failed;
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

/// Collects an email and password for signing back in.
class EmailSignInSheet extends StatefulWidget {
  const EmailSignInSheet({super.key});

  static Future<({String email, String password})?> show(BuildContext context) =>
      showModalBottomSheet<({String email, String password})>(
        context: context,
        isScrollControlled: true,
        showDragHandle: true,
        builder: (_) => const EmailSignInSheet(),
      );

  @override
  State<EmailSignInSheet> createState() => _EmailSignInSheetState();
}

class _EmailSignInSheetState extends State<EmailSignInSheet> {
  final _email = TextEditingController();
  final _password = TextEditingController();
  bool _reveal = false;

  @override
  void dispose() {
    _email.dispose();
    _password.dispose();
    super.dispose();
  }

  void _submit() {
    final email = _email.text.trim();
    if (email.isEmpty || _password.text.isEmpty) return;
    Navigator.of(context).pop((email: email, password: _password.text));
  }

  @override
  Widget build(BuildContext context) {
    final theme = Theme.of(context);
    return SafeArea(
      child: Padding(
        padding: EdgeInsets.fromLTRB(
          24,
          4,
          24,
          24 + MediaQuery.of(context).viewInsets.bottom,
        ),
        child: Column(
          mainAxisSize: MainAxisSize.min,
          crossAxisAlignment: CrossAxisAlignment.start,
          children: [
            Text('Welcome back', style: theme.textTheme.headlineSmall),
            const SizedBox(height: 6),
            Text(
              'Your rating, games and player id are waiting where you left '
              'them.',
              style: theme.textTheme.bodyMedium?.copyWith(
                color: theme.colorScheme.onSurfaceVariant,
              ),
            ),
            const SizedBox(height: 18),
            TextField(
              controller: _email,
              autofocus: true,
              keyboardType: TextInputType.emailAddress,
              autofillHints: const [AutofillHints.email],
              textInputAction: TextInputAction.next,
              decoration: const InputDecoration(
                labelText: 'Email',
                border: OutlineInputBorder(),
              ),
            ),
            const SizedBox(height: 12),
            TextField(
              controller: _password,
              obscureText: !_reveal,
              autofillHints: const [AutofillHints.password],
              onSubmitted: (_) => _submit(),
              decoration: InputDecoration(
                labelText: 'Password',
                border: const OutlineInputBorder(),
                suffixIcon: IconButton(
                  tooltip: _reveal ? 'Hide' : 'Show',
                  icon: Icon(
                    _reveal ? Icons.visibility_off : Icons.visibility,
                    size: 18,
                  ),
                  onPressed: () => setState(() => _reveal = !_reveal),
                ),
              ),
            ),
            const SizedBox(height: 18),
            SizedBox(
              width: double.infinity,
              height: 50,
              child: FilledButton(
                onPressed: _submit,
                child: const Text('Sign in'),
              ),
            ),
          ],
        ),
      ),
    );
  }
}
