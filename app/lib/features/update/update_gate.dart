import 'package:flutter/material.dart';
import 'package:url_launcher/url_launcher.dart';

import '../../core/config/app_config.dart';
import '../../core/config/config_client.dart';

/// The Android application id, as Gradle sets it.
///
/// Duplicated here because a Play listing URL is built from it and Dart cannot
/// read build.gradle.kts. `update_gate_test.dart` reads the Gradle file and
/// fails if the two drift — which they had: this pointed at
/// `com.chessmate.chessmate`, a listing that does not exist, so the one button
/// on a forced-update screen opened a Play page saying the app was not found.
const androidApplicationId = 'in.vickapp.chessmate';

/// Where to send someone who needs to update.
const _storeUrls = {
  TargetPlatformKind.android:
      'https://play.google.com/store/apps/details?id=$androidApplicationId',
  // No App Store listing yet. Null rather than a placeholder id: an absent
  // link hides the button, where `id000000000` opens a page that says the item
  // is unavailable, which reads as the app being pulled.
  TargetPlatformKind.ios: null,
};

/// Stands between the app and a build the server will not talk to.
///
/// It deliberately does **not** block the whole app. A forced update gates
/// *online* play; somebody on a plane who cannot open a saved game because a
/// version wall fired is a one-star review, and they are right. Only a genuine
/// safety or data-corruption problem justifies blocking everything, and that is
/// a decision to make deliberately rather than a default.
class UpdateGate extends StatefulWidget {
  const UpdateGate({
    super.key,
    required this.config,
    required this.child,
    this.onOpenStore,
  });

  final ConfigClient config;
  final Widget child;

  /// Injectable so tests do not launch a browser.
  final Future<void> Function()? onOpenStore;

  @override
  State<UpdateGate> createState() => _UpdateGateState();
}

class _UpdateGateState extends State<UpdateGate> {
  bool _dismissed = false;

  bool get _hasStore =>
      widget.onOpenStore != null || _storeUrls[widget.config.platform] != null;

  Future<void> _openStore() async {
    if (widget.onOpenStore != null) {
      await widget.onOpenStore!();
      return;
    }
    final url = _storeUrls[widget.config.platform];
    if (url == null) return;
    await launchUrl(Uri.parse(url), mode: LaunchMode.externalApplication);
  }

  @override
  Widget build(BuildContext context) {
    return ListenableBuilder(
      listenable: widget.config,
      builder: (context, _) {
        final gate = widget.config.gate;
        if (gate == GateDecision.allowed || _dismissed) return widget.child;

        return _BlockingScreen(
          title: gate == GateDecision.maintenance
              ? 'ChessMate is having a lie-down'
              : (widget.config.config.update.title.isEmpty
                  ? 'Time to update'
                  : widget.config.config.update.title),
          body: gate == GateDecision.maintenance
              ? (widget.config.config.maintenance.message ??
                  'We are doing some maintenance. Online play will be back shortly.')
              : (widget.config.config.update.body.isEmpty
                  ? 'This version can no longer play online. Everything you have '
                      'saved is still here.'
                  : widget.config.config.update.body),
          // No label without somewhere to send them: a button that opens
          // nothing is worse than a screen that only explains.
          primaryLabel: gate == GateDecision.maintenance || !_hasStore
              ? null
              : 'Get the update',
          onPrimary: gate == GateDecision.maintenance || !_hasStore
              ? null
              : _openStore,
          onContinueOffline: () => setState(() => _dismissed = true),
        );
      },
    );
  }
}

class _BlockingScreen extends StatelessWidget {
  const _BlockingScreen({
    required this.title,
    required this.body,
    required this.onContinueOffline,
    this.primaryLabel,
    this.onPrimary,
  });

  final String title;
  final String body;
  final String? primaryLabel;
  final Future<void> Function()? onPrimary;
  final VoidCallback onContinueOffline;

  @override
  Widget build(BuildContext context) {
    final theme = Theme.of(context);
    return Scaffold(
      body: SafeArea(
        child: Center(
          child: ConstrainedBox(
            constraints: const BoxConstraints(maxWidth: 420),
            child: Padding(
              padding: const EdgeInsets.all(28),
              child: Column(
                mainAxisSize: MainAxisSize.min,
                crossAxisAlignment: CrossAxisAlignment.start,
                children: [
                  Text(title,
                      style: theme.textTheme.headlineSmall
                          ?.copyWith(fontWeight: FontWeight.w700)),
                  const SizedBox(height: 12),
                  Text(body, style: theme.textTheme.bodyMedium),
                  const SizedBox(height: 28),
                  if (primaryLabel != null)
                    SizedBox(
                      width: double.infinity,
                      child: FilledButton(
                        onPressed: onPrimary,
                        child: Text(primaryLabel!),
                      ),
                    ),
                  const SizedBox(height: 8),
                  SizedBox(
                    width: double.infinity,
                    child: TextButton(
                      onPressed: onContinueOffline,
                      child: const Text('Keep playing offline'),
                    ),
                  ),
                ],
              ),
            ),
          ),
        ),
      ),
    );
  }
}
