import 'package:flutter/material.dart';
import 'package:flutter/services.dart';

import '../branding/app_icon.dart';
import '../home/home_style.dart';
import 'app_version.dart';

/// What this is, what version of it, and what it is built on.
class AboutPage extends StatefulWidget {
  const AboutPage({super.key});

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

  /// Everything a bug report needs, in one tap.
  ///
  /// Somebody describing a problem will not know the build number, the package
  /// name or which server they are pointed at, and those three are most of
  /// what makes a report actionable.
  void _copyDiagnostics() {
    final version = _version;
    if (version == null) return;
    Clipboard.setData(
      ClipboardData(
        text: 'ChessMate ${version.full}\n'
            'Package: ${version.packageName}\n'
            'Server: ${version.apiBaseUrl}',
      ),
    );
    ScaffoldMessenger.of(context).showSnackBar(
      const SnackBar(content: Text('Version details copied')),
    );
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
                  const AppIcon(option: IconOption.monogram, size: 88),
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
                  Text(
                    version?.full ?? '…',
                    style: const TextStyle(
                      color: brass,
                      fontSize: 15,
                      fontWeight: FontWeight.w700,
                      fontFeatures: [FontFeature.tabularFigures()],
                    ),
                  ),
                ],
              ),
            ),
            const SizedBox(height: 28),
            if (version != null) ...[
              _Row(label: 'Version', value: version.name),
              _Row(label: 'Build', value: version.build),
              _Row(label: 'Package', value: version.packageName),
              _Row(label: 'Server', value: version.apiBaseUrl),
              const SizedBox(height: 16),
              OutlinedButton.icon(
                onPressed: _copyDiagnostics,
                style: OutlinedButton.styleFrom(
                  foregroundColor: buff,
                  side: const BorderSide(color: hairline),
                ),
                icon: const Icon(Icons.copy, size: 16),
                label: const Text('Copy for a bug report'),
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
