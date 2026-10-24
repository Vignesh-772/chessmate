import 'package:flutter/material.dart';
import 'package:sign_in_with_apple/sign_in_with_apple.dart';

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
/// How somebody wants to get into an account.
enum AgeGateRoute {
  /// A brand-new account on this device. Carries the bracket that was chosen.
  guest,

  /// An account reached by Google. No bracket: the server knows whether it has
  /// seen this identity before, and only asks when it genuinely has not.
  ///
  /// The only way back into an account that already exists. There was an email
  /// and password route beside it, and two ways in is how somebody signs in
  /// with one and is then asked to link the other — the same question twice,
  /// about an account they are already holding.
  google,

  /// An account reached by Apple, on the same terms as [google]. Offered on
  /// iOS only, where App Review requires it beside Google (guideline 4.8).
  apple,
}

/// What the sheet came back with: an age for a new account, or a way back into
/// one that already exists.
typedef AgeGateChoice = ({AgeBracket? bracket, AgeGateRoute route});

class AgeGateSheet extends StatelessWidget {
  const AgeGateSheet({
    super.key,
    this.bracketOnly = false,
    this.offerApple = false,
  });

  /// Drops the ways in to an existing account, leaving only the age question.
  ///
  /// For the one case where the account is already decided and only the bracket
  /// is missing: a Google identity the server has never seen. Offering
  /// "Continue with Google" again there would ask somebody to do the thing they
  /// have just done.
  final bool bracketOnly;

  /// Shows Continue with Apple above Continue with Google.
  final bool offerApple;

  /// Returns the choice, or null if they backed out.
  static Future<AgeGateChoice?> show(
    BuildContext context, {
    bool offerApple = false,
  }) =>
      showModalBottomSheet<AgeGateChoice>(
        context: context,
        isScrollControlled: true,
        showDragHandle: true,
        builder: (_) => AgeGateSheet(offerApple: offerApple),
      );

  /// Asks only the age question. Returns null if they backed out.
  static Future<AgeBracket?> showBracket(BuildContext context) async =>
      (await showModalBottomSheet<AgeGateChoice>(
        context: context,
        isScrollControlled: true,
        showDragHandle: true,
        builder: (_) => const AgeGateSheet(bracketOnly: true),
      ))?.bracket;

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
                  onTap: () =>
                      Navigator.of(context)
                          .pop((bracket: choice.$1, route: AgeGateRoute.guest)),
                ),
              ),
            if (!bracketOnly) ...[
              const SizedBox(height: 4),
              const Divider(),
              const SizedBox(height: 4),
              // This reaches an account that may already exist, so it does not
              // ask the age question here. Signing back in must not ask it
              // again: that answer governs whether voice is available, and
              // making it re-answerable on a new phone would make the gate
              // pointless. A Google account being seen for the first time is
              // asked by `ensureSignedIn`, once the server says it needs to be.
              if (offerApple) ...[
                // Apple's own button rather than one styled to look like it:
                // App Review checks it is drawn the way Apple specifies, and
                // at least as prominent as the Google button beside it.
                SizedBox(
                  width: double.infinity,
                  child: SignInWithAppleButton(
                    text: 'Continue with Apple',
                    height: 48,
                    style: SignInWithAppleButtonStyle.white,
                    onPressed: () => Navigator.of(context)
                        .pop((bracket: null, route: AgeGateRoute.apple)),
                  ),
                ),
                const SizedBox(height: 10),
              ],
              SizedBox(
                width: double.infinity,
                height: 48,
                child: OutlinedButton.icon(
                  onPressed: () =>
                      Navigator.of(context)
                          .pop((bracket: null, route: AgeGateRoute.google)),
                  // Not the Google wordmark: the brand guidelines require the
                  // real asset at a fixed size, and a Text() stand-in drawn in
                  // the placeholder test font would be a bare rectangle anyway.
                  icon: const Icon(Icons.account_circle_outlined, size: 20),
                  label: const Text('Continue with Google'),
                ),
              ),
            ],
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
