import 'package:flutter/material.dart';

import '../../core/auth/auth_client.dart';

/// Asks which age group somebody is in, once, before their first online game.
///
/// The question is deliberately not leading. "Are you over 13?" with a Yes
/// button is a formality that teaches people to click Yes; three plain ranges
/// with no default and no highlighted option is a question.
///
/// We ask for a range and never a date of birth. The product needs to know
/// whether voice is allowed, not when somebody was born, and storing the second
/// to answer the first creates an obligation we would then have to protect,
/// justify and delete on request.
/// What the sheet came back with: an age, or a request to sign back in.
typedef AgeGateChoice = ({AgeBracket? bracket, bool returning});

class AgeGateSheet extends StatelessWidget {
  const AgeGateSheet({super.key});

  /// Returns the choice, or null if they backed out.
  static Future<AgeGateChoice?> show(BuildContext context) =>
      showModalBottomSheet<AgeGateChoice>(
        context: context,
        isScrollControlled: true,
        showDragHandle: true,
        builder: (_) => const AgeGateSheet(),
      );

  @override
  Widget build(BuildContext context) {
    final theme = Theme.of(context);
    return SafeArea(
      child: Padding(
        padding: const EdgeInsets.fromLTRB(24, 4, 24, 28),
        child: Column(
          mainAxisSize: MainAxisSize.min,
          crossAxisAlignment: CrossAxisAlignment.start,
          children: [
            Text(
              'How old are you?',
              style: theme.textTheme.headlineSmall
                  ?.copyWith(fontWeight: FontWeight.w700),
            ),
            const SizedBox(height: 8),
            Text(
              'This decides whether voice chat is available to you. We ask once '
              'and we only keep the range, never your date of birth.',
              style: theme.textTheme.bodyMedium
                  ?.copyWith(color: theme.colorScheme.onSurfaceVariant),
            ),
            const SizedBox(height: 20),
            for (final choice in const [
              (AgeBracket.under13, 'Under 13', 'Voice chat is off, and cannot be turned on.'),
              (AgeBracket.under18, '13 to 17', 'Voice chat is available but starts switched off.'),
              (AgeBracket.adult, '18 or over', 'Everything is available.'),
            ])
              Padding(
                padding: const EdgeInsets.only(bottom: 10),
                child: _Choice(
                  title: choice.$2,
                  detail: choice.$3,
                  onTap: () => Navigator.of(context)
                      .pop((bracket: choice.$1, returning: false)),
                ),
              ),
            const SizedBox(height: 4),
            const Divider(),
            const SizedBox(height: 4),
            // For somebody who has played before. Signing back in must not ask
            // the age question again: that answer governs whether voice is
            // available, and making it re-answerable on a new phone would make
            // the gate pointless.
            Center(
              child: TextButton(
                onPressed: () => Navigator.of(context)
                    .pop((bracket: null, returning: true)),
                child: const Text('I already have an account'),
              ),
            ),
          ],
        ),
      ),
    );
  }
}

class _Choice extends StatelessWidget {
  const _Choice({required this.title, required this.detail, required this.onTap});

  final String title;
  final String detail;
  final VoidCallback onTap;

  @override
  Widget build(BuildContext context) {
    final theme = Theme.of(context);
    return Material(
      color: theme.colorScheme.surfaceContainerHighest,
      borderRadius: BorderRadius.circular(10),
      child: InkWell(
        onTap: onTap,
        borderRadius: BorderRadius.circular(10),
        child: Padding(
          padding: const EdgeInsets.symmetric(horizontal: 16, vertical: 14),
          child: Row(
            children: [
              Expanded(
                child: Column(
                  crossAxisAlignment: CrossAxisAlignment.start,
                  children: [
                    Text(title,
                        style: theme.textTheme.titleMedium
                            ?.copyWith(fontWeight: FontWeight.w600)),
                    const SizedBox(height: 2),
                    Text(detail,
                        style: theme.textTheme.bodySmall?.copyWith(
                            color: theme.colorScheme.onSurfaceVariant)),
                  ],
                ),
              ),
              Icon(Icons.chevron_right, color: theme.colorScheme.onSurfaceVariant),
            ],
          ),
        ),
      ),
    );
  }
}
