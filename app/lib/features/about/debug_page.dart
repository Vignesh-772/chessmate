import 'dart:io' as io;

import 'package:chessmate_engine/chessmate_engine.dart';
import 'package:flutter/foundation.dart';
import 'package:flutter/material.dart';
import 'package:flutter/services.dart';

import '../../core/auth/auth_client.dart';
import '../../core/auth/google_identity.dart';
import '../../core/firebase/firebase_services.dart';
import '../home/home_style.dart';
import 'app_version.dart';

/// Diagnostics, reached by tapping the version on the About screen.
///
/// The things here are what make a vague report actionable — which server the
/// build talks to, whether the native engine is actually inside it, whether
/// Firebase came up — and all of them are noise to somebody who only wants to
/// play chess. Hiding them behind a deliberate gesture keeps the About screen
/// about the app and still leaves the detail one instruction away over a
/// support email.
///
/// Nothing secret is shown. No access token, no refresh token, no push token:
/// this screen is one screenshot away from being pasted into a bug report, and
/// a credential that leaks that way leaks completely. Everything below is
/// either public, or already visible in the app's own network traffic.
class DebugPage extends StatelessWidget {
  const DebugPage({super.key, required this.version, this.auth});

  final AppVersion version;

  /// Present when there is a session to act on. Drives the reviewer sign-in
  /// below; null hides it.
  final AuthClient? auth;

  /// How many taps on the version opens this.
  static const tapsToOpen = 7;

  /// When the countdown starts showing, matching Android's own developer
  /// options — silent until you are clearly doing it on purpose.
  static const tapsBeforeHint = 3;

  List<(String, String)> get _rows => [
    ('Version', version.name),
    ('Build', version.build),
    ('Package', version.packageName),
    ('Flavour', kReleaseMode ? 'release' : kProfileMode ? 'profile' : 'debug'),
    ('Server', version.apiBaseUrl),
    // The iOS pod can be absent while the app still builds and runs, so a
    // player gets the Dart engine at every level and nothing says why. This
    // row is the only place that becomes visible.
    ('Native engine', StockfishBindings.isAvailable ? 'present' : 'absent'),
    ('Firebase', FirebaseServices.instance.isAvailable ? 'up' : 'unavailable'),
    ('Platform', '${io.Platform.operatingSystem} ${io.Platform.operatingSystemVersion}'),
    ('Locale', io.Platform.localeName),
    ('Cores', '${io.Platform.numberOfProcessors}'),
    // The two rows that answer "why doesn't Google sign-in work". The first
    // says whether this build was given a client id at all; the second is
    // whatever Google's SDK actually said last, before we classified it into
    // something the interface could act on.
    ('Google client', GoogleDiagnostics.serverClientId),
    (
      'Last Google try',
      GoogleDiagnostics.lastAttempt ?? 'not tried since the app started',
    ),
  ];

  String get _asText =>
      _rows.map((row) => '${row.$1}: ${row.$2}').join('\n');

  @override
  Widget build(BuildContext context) {
    final colors = Theme.of(context).colorScheme;
    return Scaffold(
      backgroundColor: ground,
      appBar: AppBar(
        backgroundColor: ground,
        foregroundColor: buff,
        elevation: 0,
        title: const Text('Diagnostics'),
      ),
      body: SafeArea(
        top: false,
        child: ListView(
          padding: const EdgeInsets.fromLTRB(24, 8, 24, 32),
          children: [
            const Text(
              'For a bug report. None of this identifies you, and no sign-in '
              'token is shown here.',
              style: TextStyle(color: buff, fontSize: 13, height: 1.5),
            ),
            const SizedBox(height: 20),
            for (final (label, value) in _rows)
              Padding(
                padding: const EdgeInsets.symmetric(vertical: 7),
                child: Row(
                  crossAxisAlignment: CrossAxisAlignment.start,
                  children: [
                    SizedBox(
                      width: 118,
                      child: Text(
                        label,
                        style: const TextStyle(color: buff, fontSize: 13),
                      ),
                    ),
                    Expanded(
                      child: SelectableText(
                        value,
                        style: const TextStyle(
                          color: brass,
                          fontSize: 13,
                          fontFeatures: [FontFeature.tabularFigures()],
                        ),
                      ),
                    ),
                  ],
                ),
              ),
            const SizedBox(height: 20),
            OutlinedButton.icon(
              onPressed: () {
                Clipboard.setData(ClipboardData(text: _asText));
                ScaffoldMessenger.of(context).showSnackBar(
                  const SnackBar(content: Text('Diagnostics copied')),
                );
              },
              style: OutlinedButton.styleFrom(
                foregroundColor: buff,
                side: const BorderSide(color: hairline),
              ),
              icon: const Icon(Icons.copy, size: 16),
              label: const Text('Copy all'),
            ),
            if (auth case final auth?) ...[
              const SizedBox(height: 28),
              const Divider(color: hairline),
              const SizedBox(height: 16),
              const Text(
                'Store review access',
                style: TextStyle(
                  color: buff,
                  fontSize: 15,
                  fontWeight: FontWeight.w700,
                ),
              ),
              const SizedBox(height: 6),
              Text(
                'Players sign in with Google. This is the same account system '
                'reached a different way, for a reviewer on a device with no '
                'Google account signed in.',
                style: TextStyle(color: colors.outline, fontSize: 12.5, height: 1.4),
              ),
              const SizedBox(height: 12),
              OutlinedButton.icon(
                onPressed: () => _ReviewSignInSheet.show(context, auth),
                style: OutlinedButton.styleFrom(
                  foregroundColor: buff,
                  side: const BorderSide(color: hairline),
                ),
                icon: const Icon(Icons.login, size: 16),
                label: const Text('Sign in with email'),
              ),
            ],
            const SizedBox(height: 28),
            Text(
              'Reached by tapping the version $tapsToOpen times.',
              style: TextStyle(color: colors.outline, fontSize: 12),
            ),
          ],
        ),
      ),
    );
  }
}

/// Collects an email and a password, for a store reviewer.
///
/// This is not a second way for players to sign in and must not become one:
/// the account flow is Google alone, deliberately, because two doors is how
/// somebody signs in with one and is then asked to connect the other. It lives
/// behind the version tap for a single reason — a store reviewer runs the app
/// on a device we do not control and cannot be assumed to have a Google
/// account on it, and an app they cannot sign into is an app they reject.
///
/// Worth being precise about what this is and is not. It is **not** an
/// authentication bypass: it posts to the same `/v1/auth/email/sign-in` the
/// server has always exposed, the server checks the password the same way, and
/// an account with no email linked cannot use it at all. Nothing here trusts
/// the client. Hiding the route changes who finds it, not what it permits —
/// the endpoint is reachable with curl either way, which is exactly why it is
/// safe to leave the button somewhere hard to reach rather than inventing a
/// privileged path.
class _ReviewSignInSheet extends StatefulWidget {
  const _ReviewSignInSheet({required this.auth});

  final AuthClient auth;

  static Future<void> show(BuildContext context, AuthClient auth) =>
      showModalBottomSheet<void>(
        context: context,
        isScrollControlled: true,
        showDragHandle: true,
        backgroundColor: raised,
        builder: (_) => _ReviewSignInSheet(auth: auth),
      );

  @override
  State<_ReviewSignInSheet> createState() => _ReviewSignInSheetState();
}

class _ReviewSignInSheetState extends State<_ReviewSignInSheet> {
  final _email = TextEditingController();
  final _password = TextEditingController();
  bool _busy = false;
  String? _complaint;

  @override
  void dispose() {
    _email.dispose();
    _password.dispose();
    super.dispose();
  }

  Future<void> _submit() async {
    final email = _email.text.trim();
    if (email.isEmpty || _password.text.isEmpty || _busy) return;

    setState(() {
      _busy = true;
      _complaint = null;
    });
    final ok = await widget.auth.signInWithEmail(email, _password.text);
    if (!mounted) return;

    if (!ok) {
      setState(() {
        _busy = false;
        // The server's own words. A reviewer who mistypes a password needs to
        // be told that, not "something went wrong".
        _complaint = widget.auth.lastError ?? 'That did not work.';
      });
      return;
    }

    Navigator.of(context).pop();
    ScaffoldMessenger.of(context).showSnackBar(
      const SnackBar(content: Text('Signed in. Online play is available.')),
    );
  }

  @override
  Widget build(BuildContext context) {
    final colors = Theme.of(context).colorScheme;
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
            const Text(
              'Sign in with email',
              style: TextStyle(
                color: buff,
                fontSize: 20,
                fontWeight: FontWeight.w700,
              ),
            ),
            const SizedBox(height: 6),
            const Text(
              'The account signs in exactly as any other does — this screen '
              'only saves you needing a Google account on this device.',
              style: TextStyle(color: muted, fontSize: 12.5, height: 1.4),
            ),
            const SizedBox(height: 18),
            TextField(
              controller: _email,
              autofocus: true,
              enabled: !_busy,
              keyboardType: TextInputType.emailAddress,
              autofillHints: const [AutofillHints.email],
              textInputAction: TextInputAction.next,
              style: const TextStyle(color: buff),
              decoration: const InputDecoration(
                labelText: 'Email',
                border: OutlineInputBorder(),
              ),
            ),
            const SizedBox(height: 12),
            TextField(
              controller: _password,
              enabled: !_busy,
              obscureText: true,
              autofillHints: const [AutofillHints.password],
              onSubmitted: (_) => _submit(),
              style: const TextStyle(color: buff),
              decoration: const InputDecoration(
                labelText: 'Password',
                border: OutlineInputBorder(),
              ),
            ),
            if (_complaint case final complaint?) ...[
              const SizedBox(height: 12),
              Text(
                complaint,
                style: TextStyle(color: colors.error, fontSize: 12.5),
              ),
            ],
            const SizedBox(height: 18),
            SizedBox(
              width: double.infinity,
              height: 50,
              child: FilledButton(
                onPressed: _busy ? null : _submit,
                style: FilledButton.styleFrom(
                  backgroundColor: brass,
                  foregroundColor: ground,
                ),
                child: _busy
                    ? const SizedBox.square(
                        dimension: 18,
                        child: CircularProgressIndicator(strokeWidth: 2),
                      )
                    : const Text('Sign in'),
              ),
            ),
          ],
        ),
      ),
    );
  }
}
