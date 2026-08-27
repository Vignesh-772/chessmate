import 'package:flutter/material.dart';

import '../../core/haptics.dart';
import 'voice_controller.dart';

/// The voice controls for a game.
///
/// Push-to-talk rather than a toggle. A microphone somebody has left open is
/// how people get broadcast by accident, and on a phone it is also the
/// difference between a normal battery and a warm one.
class VoiceBar extends StatelessWidget {
  const VoiceBar({
    super.key,
    required this.controller,
    required this.onReport,
    required this.onBlock,
  });

  final VoiceController controller;
  final VoidCallback onReport;
  final VoidCallback onBlock;

  @override
  Widget build(BuildContext context) {
    final theme = Theme.of(context);
    return ListenableBuilder(
      listenable: controller,
      builder: (context, _) {
        final state = controller.state;

        // States with nothing to press say so in words rather than offering a
        // dead button.
        if (!controller.isAvailable) {
          return Padding(
            padding: const EdgeInsets.symmetric(horizontal: 20, vertical: 10),
            child: Row(
              children: [
                Icon(Icons.mic_off_outlined,
                    size: 18, color: theme.colorScheme.onSurfaceVariant),
                const SizedBox(width: 8),
                Expanded(
                  child: Text(
                    controller.detail ?? 'Voice chat is unavailable.',
                    style: theme.textTheme.bodySmall
                        ?.copyWith(color: theme.colorScheme.onSurfaceVariant),
                  ),
                ),
                _SafetyMenu(onReport: onReport, onBlock: onBlock),
              ],
            ),
          );
        }

        return Padding(
          padding: const EdgeInsets.symmetric(horizontal: 16, vertical: 8),
          child: Row(
            children: [
              if (state == VoiceState.idle || state == VoiceState.failed)
                // Connecting happens on its own now, so this is only ever the
                // retry after it did not work.
                Expanded(
                  child: OutlinedButton.icon(
                    onPressed: controller.join,
                    icon: const Icon(Icons.mic_none, size: 18),
                    label: Text(state == VoiceState.failed
                        ? 'Voice chat — try again'
                        : 'Connecting voice…'),
                  ),
                )
              else if (state == VoiceState.connecting)
                const Expanded(
                  child: Row(
                    children: [
                      SizedBox(
                        width: 16,
                        height: 16,
                        child: CircularProgressIndicator(strokeWidth: 2),
                      ),
                      SizedBox(width: 10),
                      Text('Joining voice chat…'),
                    ],
                  ),
                )
              else ...[
                _PushToTalk(controller: controller),
                const SizedBox(width: 12),
                Expanded(child: _OpponentStatus(controller: controller)),
              ],
              _SafetyMenu(onReport: onReport, onBlock: onBlock),
            ],
          ),
        );
      },
    );
  }
}

/// The microphone button.
///
/// A toggle, not push-to-talk. Holding a button down is fine when talking is
/// the only thing your hand is doing; here the same hand has to drag pieces
/// around a board, and you cannot do both. Chess is slow enough that leaving
/// the microphone open between moves is the normal way to play it.
class _PushToTalk extends StatelessWidget {
  const _PushToTalk({required this.controller});
  final VoiceController controller;

  @override
  Widget build(BuildContext context) {
    final theme = Theme.of(context);
    final live = controller.state == VoiceState.transmitting;
    return Semantics(
      button: true,
      toggled: live,
      label: 'Microphone',
      value: live ? 'On' : 'Off',
      child: GestureDetector(
        onTap: () {
          Haptics.selection();
          controller.setTransmitting(!live);
        },
        child: AnimatedContainer(
          duration: const Duration(milliseconds: 120),
          padding: const EdgeInsets.symmetric(horizontal: 18, vertical: 11),
          decoration: BoxDecoration(
            color: live
                ? theme.colorScheme.primary
                : theme.colorScheme.surfaceContainerHighest,
            borderRadius: BorderRadius.circular(24),
          ),
          child: Row(
            mainAxisSize: MainAxisSize.min,
            children: [
              Icon(live ? Icons.mic : Icons.mic_none,
                  size: 18,
                  color: live
                      ? theme.colorScheme.onPrimary
                      : theme.colorScheme.onSurface),
              const SizedBox(width: 8),
              Text(
                live ? 'Mic on' : 'Mic off',
                style: theme.textTheme.labelLarge?.copyWith(
                  color: live
                      ? theme.colorScheme.onPrimary
                      : theme.colorScheme.onSurface,
                  fontWeight: FontWeight.w600,
                ),
              ),
            ],
          ),
        ),
      ),
    );
  }
}

class _OpponentStatus extends StatelessWidget {
  const _OpponentStatus({required this.controller});
  final VoiceController controller;

  @override
  Widget build(BuildContext context) {
    final theme = Theme.of(context);
    final muted = controller.opponentMuted;
    return InkWell(
      onTap: () => controller.setOpponentMuted(!muted),
      borderRadius: BorderRadius.circular(6),
      child: Padding(
        padding: const EdgeInsets.symmetric(horizontal: 8, vertical: 6),
        child: Row(
          children: [
            Icon(
              muted
                  ? Icons.volume_off
                  : (controller.opponentSpeaking
                      ? Icons.graphic_eq
                      : Icons.volume_up_outlined),
              size: 18,
              color: muted
                  ? theme.colorScheme.error
                  : (controller.opponentSpeaking
                      ? theme.colorScheme.primary
                      : theme.colorScheme.onSurfaceVariant),
            ),
            const SizedBox(width: 6),
            Text(
              muted ? 'Muted' : (controller.opponentSpeaking ? 'Speaking' : 'Opponent'),
              style: theme.textTheme.bodySmall
                  ?.copyWith(color: theme.colorScheme.onSurfaceVariant),
            ),
          ],
        ),
      ),
    );
  }
}

/// Block and report.
///
/// Present whether or not voice is on: both app stores require a way to block
/// and a way to report wherever people can reach each other, and text chat and
/// simply being matched already qualify.
class _SafetyMenu extends StatelessWidget {
  const _SafetyMenu({required this.onReport, required this.onBlock});

  final VoidCallback onReport;
  final VoidCallback onBlock;

  @override
  Widget build(BuildContext context) => PopupMenuButton<String>(
        tooltip: 'Block or report',
        icon: const Icon(Icons.more_horiz, size: 20),
        onSelected: (value) => value == 'block' ? onBlock() : onReport(),
        itemBuilder: (context) => const [
          PopupMenuItem(
            value: 'block',
            child: ListTile(
              dense: true,
              contentPadding: EdgeInsets.zero,
              leading: Icon(Icons.block, size: 18),
              title: Text('Block this player'),
              subtitle: Text('You will not be matched again'),
            ),
          ),
          PopupMenuItem(
            value: 'report',
            child: ListTile(
              dense: true,
              contentPadding: EdgeInsets.zero,
              leading: Icon(Icons.flag_outlined, size: 18),
              title: Text('Report'),
              subtitle: Text('Blocks them as well'),
            ),
          ),
        ],
      );
}
