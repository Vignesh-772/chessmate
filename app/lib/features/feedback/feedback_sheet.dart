import 'dart:async';

import 'package:flutter/material.dart';

import '../../core/firebase/telemetry.dart';
import '../home/home_style.dart';
import 'feedback_gate.dart';

/// Asks how it is going, once, at a moment somebody is not busy.
///
/// One question and an optional sentence. A survey gets abandoned; a single
/// tap gets answered, and the sentence is there for the people who want to say
/// something specific.
class FeedbackSheet extends StatefulWidget {
  const FeedbackSheet({super.key});

  /// Shows the prompt if the rules say to, and records what happened.
  ///
  /// Safe to call after any finished game: it decides for itself.
  static Future<void> maybeAsk(
    BuildContext context, {
    required int gamesPlayed,
    required bool justLost,
  }) async {
    final gate = FeedbackGate.instance;
    await gate.load();
    if (!gate.shouldAsk(
      gamesPlayed: gamesPlayed,
      justLost: justLost,
      now: DateTime.now(),
    )) {
      return;
    }
    if (!context.mounted) return;
    // Captured before the next await, so the sheet is never opened against a
    // context that has since gone away.
    final navigator = Navigator.of(context);

    await gate.recordAsked(DateTime.now());
    final answered = await navigator.push<bool>(
      ModalBottomSheetRoute<bool>(
        isScrollControlled: true,
        showDragHandle: true,
        backgroundColor: raised,
        builder: (_) => const FeedbackSheet(),
      ),
    );

    if (answered ?? false) {
      await gate.recordGiven();
    } else {
      await gate.recordDeclined();
    }
  }

  @override
  State<FeedbackSheet> createState() => _FeedbackSheetState();
}

class _FeedbackSheetState extends State<FeedbackSheet> {
  final _note = TextEditingController();
  int? _rating;

  @override
  void dispose() {
    _note.dispose();
    super.dispose();
  }

  void _send() {
    final rating = _rating;
    if (rating == null) return;
    unawaited(Telemetry.log(Telemetry.feedbackGiven, {
      'rating': rating,
      // Whether they wrote anything, not what they wrote. Free text goes to
      // the analytics dashboard over my dead body: people put real things in
      // these boxes.
      'has_note': (_note.text.trim().isNotEmpty).toString(),
    }));
    Navigator.of(context).pop(true);
  }

  @override
  Widget build(BuildContext context) => Padding(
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
              'How is ChessMate going?',
              style: TextStyle(
                color: buff,
                fontSize: 20,
                fontWeight: FontWeight.w800,
              ),
            ),
            const SizedBox(height: 6),
            const Text(
              'One tap is plenty. We only ask once.',
              style: TextStyle(color: muted, fontSize: 13),
            ),
            const SizedBox(height: 18),
            Row(
              mainAxisAlignment: MainAxisAlignment.spaceEvenly,
              children: [
                for (final option in const [
                  (1, Icons.sentiment_dissatisfied, 'Not great'),
                  (2, Icons.sentiment_neutral, 'Fine'),
                  (3, Icons.sentiment_satisfied, 'Good'),
                  (4, Icons.sentiment_very_satisfied, 'Love it'),
                ])
                  _Face(
                    icon: option.$2,
                    label: option.$3,
                    selected: _rating == option.$1,
                    onTap: () => setState(() => _rating = option.$1),
                  ),
              ],
            ),
            const SizedBox(height: 18),
            TextField(
              controller: _note,
              maxLines: 3,
              maxLength: 500,
              style: const TextStyle(color: buff),
              decoration: const InputDecoration(
                hintText: 'Anything you would change? (optional)',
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
            const SizedBox(height: 14),
            Row(
              children: [
                Expanded(
                  child: TextButton(
                    onPressed: () => Navigator.of(context).pop(false),
                    style: TextButton.styleFrom(foregroundColor: muted),
                    child: const Text('Not now'),
                  ),
                ),
                const SizedBox(width: 10),
                Expanded(
                  flex: 2,
                  child: PrimaryButton(
                    label: 'Send',
                    onPressed: _rating == null ? null : _send,
                  ),
                ),
              ],
            ),
          ],
        ),
      );
}

class _Face extends StatelessWidget {
  const _Face({
    required this.icon,
    required this.label,
    required this.selected,
    required this.onTap,
  });

  final IconData icon;
  final String label;
  final bool selected;
  final VoidCallback onTap;

  @override
  Widget build(BuildContext context) => InkWell(
        onTap: onTap,
        borderRadius: BorderRadius.circular(10),
        child: Padding(
          padding: const EdgeInsets.symmetric(horizontal: 10, vertical: 8),
          child: Column(
            children: [
              Icon(icon, size: 30, color: selected ? brass : muted),
              const SizedBox(height: 6),
              Text(
                label,
                style: TextStyle(
                  color: selected ? buff : muted,
                  fontSize: 11.5,
                  fontWeight: selected ? FontWeight.w700 : FontWeight.w500,
                ),
              ),
            ],
          ),
        ),
      );
}
