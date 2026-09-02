import 'dart:async';

import 'package:flutter/material.dart';
import 'package:url_launcher/url_launcher.dart';

import '../../core/config/app_config.dart';
import '../../core/config/config_client.dart';
import 'play_update.dart';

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
    this.playUpdates,
    this.now,
  });

  final ConfigClient config;
  final Widget child;

  /// Injectable so tests do not launch a browser.
  final Future<void> Function()? onOpenStore;

  /// Play's own update flow. Null skips it entirely, which is what every test
  /// and every non-Play install gets — the blocking screen below is unaffected
  /// either way, because that is the half that enforces.
  final PlayUpdates? playUpdates;

  /// Injectable so a nag interval can be tested without waiting three days.
  final DateTime Function()? now;

  @override
  State<UpdateGate> createState() => _UpdateGateState();
}

class _UpdateGateState extends State<UpdateGate> {
  bool _dismissed = false;

  /// Set once a flexible download has finished and is waiting to install.
  bool _readyToInstall = false;

  /// So the check runs once per config version rather than once per rebuild —
  /// `build` fires on every clock tick behind this widget.
  int? _actedOn;

  StreamSubscription<void>? _downloads;

  DateTime get _now => (widget.now ?? DateTime.now)();

  @override
  void initState() {
    super.initState();
    final play = widget.playUpdates;
    if (play != null) {
      _downloads = play.downloaded.listen((_) {
        if (mounted) setState(() => _readyToInstall = true);
      });
    }
    widget.config.addListener(_considerUpdate);
    _considerUpdate();
  }

  @override
  void dispose() {
    widget.config.removeListener(_considerUpdate);
    unawaited(_downloads?.cancel());
    super.dispose();
  }

  /// Asks Play for an update, as hard as the config says to.
  ///
  /// Play is the delivery mechanism and the config is the policy: which of the
  /// two flows to run is decided here, from the same document that decides
  /// whether the blocking screen appears, so there is one place to change and
  /// one answer to reason about.
  Future<void> _considerUpdate() async {
    final play = widget.playUpdates;
    if (play == null || !mounted) return;

    final config = widget.config.config;
    if (_actedOn == config.configVersion) return;
    _actedOn = config.configVersion;

    final build = widget.config.buildNumber;
    await UpdateNags.instance.load();

    final urgency = urgencyFor(
      config: config,
      platform: widget.config.platform,
      build: build,
      nagsSoFar: UpdateNags.instance.countFor(build),
      lastNagAt: UpdateNags.instance.lastAtFor(build),
      now: _now,
    );
    if (urgency == UpdateUrgency.none) return;

    final state = await play.check();
    // Play has nothing to offer: not installed from Play, or the new build has
    // not reached this account's track yet. The blocking screen below still
    // applies if they are under the floor, which is the case that matters.
    if (!state.available) return;

    switch (urgency) {
      case UpdateUrgency.immediate:
        if (state.immediateAllowed) {
          await play.immediate();
        } else if (state.flexibleAllowed) {
          // Play will not run the blocking flow for this update. Getting the
          // bytes down anyway is strictly better than doing nothing, and the
          // floor still holds them out of online play meanwhile.
          await play.flexible();
        }

      case UpdateUrgency.flexible:
        if (!state.flexibleAllowed) return;
        // Recorded before the flow rather than after: somebody who dismisses
        // it has still been asked, and not counting that is how an "optional"
        // prompt becomes one that appears on every single launch.
        await UpdateNags.instance.record(build, _now);
        await play.flexible();

      case UpdateUrgency.none:
        return;
    }
  }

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
        if (gate == GateDecision.allowed || _dismissed) {
          return _readyToInstall
              ? _WithInstallBar(
                  onInstall: () => widget.playUpdates?.complete(),
                  onDismiss: () => setState(() => _readyToInstall = false),
                  child: widget.child,
                )
              : widget.child;
        }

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

/// A strip above the app saying a downloaded update is waiting to install.
///
/// A bar rather than a SnackBar: the download finishes at a moment nobody
/// chose — possibly mid-game — and a toast that vanishes after four seconds
/// would be missed by exactly the people it is for. It is dismissible, because
/// this is the *flexible* flow and interrupting a game to install something is
/// the opposite of what flexible means.
class _WithInstallBar extends StatelessWidget {
  const _WithInstallBar({
    required this.child,
    required this.onInstall,
    required this.onDismiss,
  });

  final Widget child;
  final VoidCallback onInstall;
  final VoidCallback onDismiss;

  @override
  Widget build(BuildContext context) {
    final colors = Theme.of(context).colorScheme;
    return Column(
      children: [
        Material(
          color: colors.secondaryContainer,
          child: SafeArea(
            bottom: false,
            child: Padding(
              padding: const EdgeInsets.fromLTRB(16, 8, 8, 8),
              child: Row(
                children: [
                  Icon(Icons.download_done,
                      size: 18, color: colors.onSecondaryContainer),
                  const SizedBox(width: 10),
                  Expanded(
                    child: Text(
                      'An update is ready to install.',
                      style: TextStyle(
                        color: colors.onSecondaryContainer,
                        fontSize: 13,
                      ),
                    ),
                  ),
                  TextButton(
                    onPressed: onInstall,
                    child: const Text('Restart'),
                  ),
                  IconButton(
                    tooltip: 'Not now',
                    iconSize: 18,
                    onPressed: onDismiss,
                    icon: Icon(Icons.close, color: colors.onSecondaryContainer),
                  ),
                ],
              ),
            ),
          ),
        ),
        Expanded(child: child),
      ],
    );
  }
}
