import 'package:flutter/material.dart';

import '../../core/auth/auth_client.dart';

/// Deleting your account, from inside the app.
///
/// Google Play requires this route to exist alongside the one on the website,
/// and the two are not the same thing. Here the person is already signed in, so
/// the account is proven and the server erases it immediately — there is no
/// request to file and nobody to wait for. The web form exists for somebody who
/// can no longer get this far.
///
/// The confirmation is deliberately a second, destructive step rather than a
/// switch: this is the one action in the app with nothing behind it to undo.
abstract final class DeleteAccount {
  /// Asks, then deletes. Returns true when the account is gone.
  static Future<bool> show(BuildContext context, AuthClient auth) async {
    final confirmed = await showDialog<bool>(
      context: context,
      builder: (context) => const _ConfirmDialog(),
    );
    if (confirmed != true || !context.mounted) return false;

    final messenger = ScaffoldMessenger.of(context);
    final deleting = showDialog<void>(
      context: context,
      barrierDismissible: false,
      builder: (_) => const _DeletingDialog(),
    );

    final gone = await auth.deleteAccount();

    // The progress dialog is dismissed by its own route, not by the context
    // that opened it, which may already be on its way out.
    if (context.mounted) Navigator.of(context).pop();
    await deleting;

    messenger.showSnackBar(
      SnackBar(
        content: Text(
          gone
              ? 'Your account has been deleted.'
              : auth.lastError ?? 'Could not delete the account just now.',
        ),
      ),
    );
    return gone;
  }
}

class _ConfirmDialog extends StatelessWidget {
  const _ConfirmDialog();

  @override
  Widget build(BuildContext context) {
    final colors = Theme.of(context).colorScheme;
    return AlertDialog(
      title: const Text('Delete your account?'),
      content: const Column(
        mainAxisSize: MainAxisSize.min,
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          Text('This erases, for good:'),
          SizedBox(height: 12),
          _Gone('Your account and display name'),
          _Gone('Every way of signing in to it'),
          _Gone('Your rating and the games you played'),
          _Gone('Tournament and private room membership'),
          _Gone('Blocks you set, and reports you filed'),
          SizedBox(height: 12),
          Text(
            'It cannot be undone. Signing in again later starts a new account '
            'with a new rating.',
          ),
        ],
      ),
      actions: [
        TextButton(
          onPressed: () => Navigator.of(context).pop(false),
          child: const Text('Keep my account'),
        ),
        TextButton(
          onPressed: () => Navigator.of(context).pop(true),
          style: TextButton.styleFrom(foregroundColor: colors.error),
          child: const Text('Delete'),
        ),
      ],
    );
  }
}

/// One line of the list, with a bullet a screen reader should not announce.
class _Gone extends StatelessWidget {
  const _Gone(this.label);

  final String label;

  @override
  Widget build(BuildContext context) {
    return Padding(
      padding: const EdgeInsets.only(bottom: 4),
      child: Row(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          const ExcludeSemantics(child: Text('•  ')),
          Expanded(child: Text(label)),
        ],
      ),
    );
  }
}

class _DeletingDialog extends StatelessWidget {
  const _DeletingDialog();

  @override
  Widget build(BuildContext context) {
    return const AlertDialog(
      content: Row(
        children: [
          SizedBox(
            width: 20,
            height: 20,
            child: CircularProgressIndicator(strokeWidth: 2),
          ),
          SizedBox(width: 16),
          Expanded(child: Text('Deleting your account…')),
        ],
      ),
    );
  }
}
