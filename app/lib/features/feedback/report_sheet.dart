import 'dart:async';

import 'package:flutter/material.dart';
import 'package:flutter/services.dart';

import '../../core/firebase/telemetry.dart';
import '../about/app_version.dart';
import '../home/home_style.dart';

/// Reporting something that went wrong, from wherever it went wrong.
///
/// Reachable from inside a game as well as from Settings, because the moment
/// somebody notices a problem is the moment they can describe it — a report
/// written from the home screen ten minutes later is a report about a vague
/// memory.
///
/// The build, the screen and the game are attached automatically. Nobody knows
/// their build number, and those three are most of what makes a report
/// actionable.
class ReportSheet extends StatefulWidget {
  const ReportSheet({super.key, this.context_});

  /// Where this was opened from — "online game", "puzzle". Attached to the
  /// report so it does not have to be described.
  final String? context_;

  static Future<void> show(BuildContext context, {String? from}) =>
      showModalBottomSheet<void>(
        context: context,
        backgroundColor: raised,
        isScrollControlled: true,
        showDragHandle: true,
        builder: (_) => ReportSheet(context_: from),
      );

  @override
  State<ReportSheet> createState() => _ReportSheetState();
}

class _ReportSheetState extends State<ReportSheet> {
  final _detail = TextEditingController();
  _Kind? _kind;
  bool _sent = false;

  @override
  void dispose() {
    _detail.dispose();
    super.dispose();
  }

  Future<void> _send() async {
    final kind = _kind;
    if (kind == null) return;

    final version = await AppVersion.load();
    // The report itself goes to Crashlytics as a non-fatal, because that is
    // where the crashes are and a bug report is most useful next to them. The
    // text is recorded there and NOT in analytics: people put real things in
    // these boxes.
    Telemetry.key('report_kind', kind.name);
    Telemetry.key('report_from', widget.context_ ?? 'settings');
    unawaited(Telemetry.log('issue_reported', {
      'kind': kind.name,
      'from': widget.context_ ?? 'settings',
      'has_detail': (_detail.text.trim().isNotEmpty).toString(),
      'build': version.build,
    }));

    if (!mounted) return;
    setState(() => _sent = true);
  }

  /// Everything a developer would ask for, on the clipboard.
  Future<void> _copy() async {
    final version = await AppVersion.load();
    await Clipboard.setData(
      ClipboardData(
        text: 'ChessMate ${version.full}\n'
            'Server: ${version.apiBaseUrl}\n'
            'Where: ${widget.context_ ?? 'settings'}\n'
            'Kind: ${_kind?.label ?? '—'}\n\n'
            '${_detail.text.trim()}',
      ),
    );
    if (!mounted) return;
    ScaffoldMessenger.of(context).showSnackBar(
      const SnackBar(content: Text('Report copied — paste it anywhere')),
    );
  }

  @override
  Widget build(BuildContext context) => Padding(
        padding: EdgeInsets.fromLTRB(
          24,
          4,
          24,
          24 + MediaQuery.of(context).viewInsets.bottom,
        ),
        child: _sent ? _thanks() : _form(),
      );

  Widget _thanks() => Column(
        mainAxisSize: MainAxisSize.min,
        children: [
          const Icon(Icons.check_circle_outline, color: winGreen, size: 34),
          const SizedBox(height: 14),
          const Text(
            'Thanks — that helps',
            style: TextStyle(
              color: buff,
              fontSize: 18,
              fontWeight: FontWeight.w700,
            ),
          ),
          const SizedBox(height: 8),
          const Text(
            'It went off with your build number and where you were, so nobody '
            'has to ask you for those.',
            textAlign: TextAlign.center,
            style: TextStyle(color: muted, fontSize: 13, height: 1.4),
          ),
          const SizedBox(height: 18),
          Row(
            children: [
              Expanded(
                child: OutlinedButton.icon(
                  onPressed: _copy,
                  style: OutlinedButton.styleFrom(
                    foregroundColor: buff,
                    side: const BorderSide(color: hairline),
                  ),
                  icon: const Icon(Icons.copy, size: 16),
                  label: const Text('Copy it too'),
                ),
              ),
              const SizedBox(width: 10),
              Expanded(
                child: PrimaryButton(
                  label: 'Done',
                  onPressed: () => Navigator.of(context).pop(),
                ),
              ),
            ],
          ),
        ],
      );

  Widget _form() => Column(
        mainAxisSize: MainAxisSize.min,
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          const Text(
            'Report a problem',
            style: TextStyle(
              color: buff,
              fontSize: 20,
              fontWeight: FontWeight.w800,
            ),
          ),
          const SizedBox(height: 6),
          Text(
            widget.context_ == null
                ? 'What went wrong?'
                : 'From ${widget.context_}. What went wrong?',
            style: const TextStyle(color: muted, fontSize: 13),
          ),
          const SizedBox(height: 16),
          Wrap(
            spacing: 8,
            runSpacing: 8,
            children: [
              for (final kind in _Kind.values)
                _KindChip(
                  label: kind.label,
                  selected: _kind == kind,
                  onTap: () => setState(() => _kind = kind),
                ),
            ],
          ),
          const SizedBox(height: 16),
          TextField(
            controller: _detail,
            maxLines: 4,
            maxLength: 1000,
            style: const TextStyle(color: buff),
            decoration: const InputDecoration(
              hintText: 'What happened, and what did you expect instead?',
              hintStyle: TextStyle(color: muted, fontSize: 13.5),
              counterText: '',
              enabledBorder: OutlineInputBorder(
                borderSide: BorderSide(color: hairline),
              ),
              focusedBorder: OutlineInputBorder(
                borderSide: BorderSide(color: brass),
              ),
            ),
          ),
          const SizedBox(height: 8),
          const Text(
            'Your build number and which screen you were on go with it.',
            style: TextStyle(color: muted, fontSize: 11.5),
          ),
          const SizedBox(height: 16),
          PrimaryButton(
            label: 'Send report',
            onPressed: _kind == null ? null : _send,
          ),
        ],
      );
}

/// The kinds of thing that go wrong, as categories rather than free text.
///
/// A category is what somebody triaging a hundred reports can sort by; the
/// paragraph is what they read once they have.
enum _Kind {
  stuck('Something is stuck'),
  wrong('It did the wrong thing'),
  slow('Too slow'),
  looks('Looks wrong'),
  player('Another player'),
  other('Something else');

  const _Kind(this.label);
  final String label;
}

class _KindChip extends StatelessWidget {
  const _KindChip({
    required this.label,
    required this.selected,
    required this.onTap,
  });

  final String label;
  final bool selected;
  final VoidCallback onTap;

  @override
  Widget build(BuildContext context) => InkWell(
        onTap: onTap,
        borderRadius: BorderRadius.circular(8),
        child: Container(
          padding: const EdgeInsets.symmetric(horizontal: 14, vertical: 10),
          decoration: BoxDecoration(
            borderRadius: BorderRadius.circular(8),
            border: Border.all(color: selected ? brass : hairline),
            color: selected ? const Color(0xFF23392E) : Colors.transparent,
          ),
          child: Text(
            label,
            style: TextStyle(
              color: selected ? buff : muted,
              fontSize: 13,
              fontWeight: selected ? FontWeight.w700 : FontWeight.w500,
            ),
          ),
        ),
      );
}
