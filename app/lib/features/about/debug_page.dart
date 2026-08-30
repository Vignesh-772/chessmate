import 'dart:io' as io;

import 'package:chessmate_engine/chessmate_engine.dart';
import 'package:flutter/foundation.dart';
import 'package:flutter/material.dart';
import 'package:flutter/services.dart';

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
  const DebugPage({super.key, required this.version});

  final AppVersion version;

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
