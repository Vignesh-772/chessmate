import 'package:flutter/material.dart';
import 'package:flutter/services.dart';

import '../../core/auth/auth_client.dart';
import '../branding/app_icon.dart';
import '../home/home_style.dart';
import 'app_version.dart';
import 'debug_page.dart';

/// What this is, what version of it, and what it is built on.
class AboutPage extends StatefulWidget {
  const AboutPage({super.key, this.auth});

  /// Passed through to the diagnostics screen, which is the one place email
  /// sign-in still exists — for store reviewers, who cannot be assumed to have
  /// a Google account on the test device. Null hides that section entirely.
  final AuthClient? auth;

  @override
  State<AboutPage> createState() => _AboutPageState();
}

class _AboutPageState extends State<AboutPage> {
  AppVersion? _version;

  @override
  void initState() {
    super.initState();
    AppVersion.load().then((version) {
      if (mounted) setState(() => _version = version);
    });
  }

  /// Taps on the version so far. Reset once the diagnostics screen opens.
  int _taps = 0;

  void _copyVersion() {
    final version = _version;
    if (version == null) return;
    Clipboard.setData(ClipboardData(text: 'ChessMate ${version.full}'));
    ScaffoldMessenger.of(context).showSnackBar(
      const SnackBar(content: Text('Version copied')),
    );
  }

  /// Counts taps on the version towards the diagnostics screen.
  ///
  /// Silent for the first few, so nobody prodding the screen is told there is
  /// something to find; once the count is clearly deliberate it says how many
  /// are left, because a hidden thing you cannot finish reaching is a worse
  /// experience than no hidden thing at all.
  void _tapVersion() {
    final version = _version;
    if (version == null) return;

    _taps++;
    final left = DebugPage.tapsToOpen - _taps;
    final messenger = ScaffoldMessenger.of(context);

    if (left <= 0) {
      _taps = 0;
      messenger.hideCurrentSnackBar();
      Navigator.of(context).push(
        MaterialPageRoute<void>(
          builder: (_) => DebugPage(version: version, auth: widget.auth),
        ),
      );
      return;
    }

    if (_taps > DebugPage.tapsBeforeHint) {
      messenger.hideCurrentSnackBar();
      messenger.showSnackBar(
        SnackBar(
          duration: const Duration(milliseconds: 900),
          content: Text(
            left == 1 ? '1 more tap' : '$left more taps',
          ),
        ),
      );
    }
  }

  @override
  Widget build(BuildContext context) {
    final version = _version;
    return Scaffold(
      backgroundColor: ground,
      appBar: AppBar(
        backgroundColor: ground,
        foregroundColor: buff,
        elevation: 0,
        title: const Text('About'),
      ),
      body: SafeArea(
        top: false,
        child: ListView(
          padding: const EdgeInsets.fromLTRB(24, 16, 24, 32),
          children: [
            Center(
              child: Column(
                children: [
                  const AppIcon(size: 88),
                  const SizedBox(height: 16),
                  const Text(
                    'ChessMate',
                    style: TextStyle(
                      color: buff,
                      fontSize: 26,
                      fontWeight: FontWeight.w800,
                      letterSpacing: -0.8,
                    ),
                  ),
                  const SizedBox(height: 4),
                  // The tap target for the diagnostics screen. Deliberately
                  // undecorated: it should look like the version, because to
                  // almost everybody that is all it is.
                  GestureDetector(
                    behavior: HitTestBehavior.opaque,
                    onTap: _tapVersion,
                    child: Padding(
                      padding: const EdgeInsets.symmetric(
                        horizontal: 24,
                        vertical: 6,
                      ),
                      child: Text(
                        version?.full ?? '…',
                        style: const TextStyle(
                          color: brass,
                          fontSize: 15,
                          fontWeight: FontWeight.w700,
                          fontFeatures: [FontFeature.tabularFigures()],
                        ),
                      ),
                    ),
                  ),
                ],
              ),
            ),
            const SizedBox(height: 28),
            if (version != null) ...[
              _Row(label: 'Version', value: version.name),
              _Row(label: 'Build', value: version.build),
              const SizedBox(height: 16),
              OutlinedButton.icon(
                onPressed: _copyVersion,
                style: OutlinedButton.styleFrom(
                  foregroundColor: buff,
                  side: const BorderSide(color: hairline),
                ),
                icon: const Icon(Icons.copy, size: 16),
                label: const Text('Copy version'),
              ),
            ],
            const SizedBox(height: 32),
            const Eyebrow('Built with'),
            const SizedBox(height: 10),
            const _Credit(
              name: 'Stockfish 11',
              detail: 'The offline opponent. GPL-3.0-or-later, which is why '
                  'this app is too.',
            ),
            const _Credit(
              name: 'dartchess',
              detail: 'The rules the board draws with. The server keeps its '
                  'own copy and decides every move.',
            ),
            const _Credit(
              name: 'LiveKit',
              detail: 'Voice chat between players.',
            ),
            const SizedBox(height: 28),
            const Text(
              'The pieces and the icon are drawn in this repository rather '
              'than licensed, which is why the knight is the way it is.',
              style: TextStyle(color: muted, fontSize: 12.5, height: 1.45),
            ),
          ],
        ),
      ),
    );
  }
}

class _Row extends StatelessWidget {
  const _Row({required this.label, required this.value});

  final String label;
  final String value;

  @override
  Widget build(BuildContext context) => Padding(
        padding: const EdgeInsets.symmetric(vertical: 7),
        child: Row(
          crossAxisAlignment: CrossAxisAlignment.start,
          children: [
            SizedBox(
              width: 84,
              child: Text(
                label,
                style: const TextStyle(color: muted, fontSize: 13),
              ),
            ),
            Expanded(
              child: SelectableText(
                value,
                style: const TextStyle(
                  color: buff,
                  fontSize: 13,
                  fontFeatures: [FontFeature.tabularFigures()],
                ),
              ),
            ),
          ],
        ),
      );
}

class _Credit extends StatelessWidget {
  const _Credit({required this.name, required this.detail});

  final String name;
  final String detail;

  @override
  Widget build(BuildContext context) => Padding(
        padding: const EdgeInsets.only(bottom: 14),
        child: Column(
          crossAxisAlignment: CrossAxisAlignment.start,
          children: [
            Text(
              name,
              style: const TextStyle(
                color: buff,
                fontSize: 14.5,
                fontWeight: FontWeight.w700,
              ),
            ),
            const SizedBox(height: 2),
            Text(
              detail,
              style: const TextStyle(color: muted, fontSize: 12.5, height: 1.4),
            ),
          ],
        ),
      );
}
