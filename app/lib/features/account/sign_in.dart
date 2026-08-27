import 'package:flutter/material.dart';

import '../../core/auth/auth_client.dart';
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
  AuthClient auth,
) async {
  if (auth.isSignedIn) return SignInOutcome.signedIn;
  if (await auth.restore()) return SignInOutcome.signedIn;
  if (!context.mounted) return SignInOutcome.cancelled;

  // Anybody who has played before and linked an email is signing back IN, not
  // starting over. Asking their age again would be both odd and dangerous: it
  // is the answer that governs whether they may use voice, and it must not be
  // re-answerable on a new phone.
  final choice = await AgeGateSheet.show(context);
  if (choice == null) return SignInOutcome.cancelled;

  if (choice.returning) {
    if (!context.mounted) return SignInOutcome.cancelled;
    final credentials = await EmailSignInSheet.show(context);
    if (credentials == null) return SignInOutcome.cancelled;
    if (await auth.signInWithEmail(credentials.email, credentials.password)) {
      return SignInOutcome.signedIn;
    }
    if (!context.mounted) return SignInOutcome.failed;
    final retry = await ConnectionProblem.show(context, auth);
    if (retry && context.mounted) return ensureSignedIn(context, auth);
    return SignInOutcome.failed;
  }

  final bracket = choice.bracket!;
  if (await auth.signInAsGuest(bracket)) return SignInOutcome.signedIn;
  if (!context.mounted) return SignInOutcome.failed;

  final retry = await ConnectionProblem.show(context, auth);
  if (retry && context.mounted) return ensureSignedIn(context, auth);
  return SignInOutcome.failed;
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
