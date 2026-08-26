import 'package:flutter/material.dart';

// The landing screen runs on its own dark ground rather than the Material
// surface. It is the one screen that is a shop window rather than a workspace,
// and the pieces read best lit against something deep.
const ground = Color(0xFF10201A);
const raised = Color(0xFF16291F);
const buff = Color(0xFFE8EBE3);
const muted = Color(0xFF8FA396);
const brass = Color(0xFFC9A227);
const hairline = Color(0xFF23392E);
const winGreen = Color(0xFF4FA97B);

class Eyebrow extends StatelessWidget {
  const Eyebrow(this.text, {super.key});
  final String text;

  @override
  Widget build(BuildContext context) => Text(
        text.toUpperCase(),
        style: const TextStyle(
          color: muted,
          fontSize: 10.5,
          fontWeight: FontWeight.w700,
          letterSpacing: 1.6,
        ),
      );
}

class ChipButton extends StatelessWidget {
  const ChipButton({super.key, required this.label, required this.onTap});
  final String label;
  final VoidCallback? onTap;

  @override
  Widget build(BuildContext context) {
    final enabled = onTap != null;
    return Material(
      color: Colors.transparent,
      child: InkWell(
        onTap: onTap,
        borderRadius: BorderRadius.circular(8),
        child: Container(
          padding: const EdgeInsets.symmetric(horizontal: 16, vertical: 11),
          decoration: BoxDecoration(
            borderRadius: BorderRadius.circular(8),
            border: Border.all(color: hairline),
            color: enabled ? const Color(0xFF1C3327) : Colors.transparent,
          ),
          child: Text(
            label,
            style: TextStyle(
              color: enabled ? buff : muted.withValues(alpha: 0.5),
              fontSize: 14,
              fontWeight: FontWeight.w600,
              fontFeatures: const [FontFeature.tabularFigures()],
            ),
          ),
        ),
      ),
    );
  }
}

/// The brass primary button used for the one thing each tab is really for.
class PrimaryButton extends StatelessWidget {
  const PrimaryButton({
    super.key,
    required this.label,
    required this.onPressed,
  });

  final String label;
  final VoidCallback? onPressed;

  @override
  Widget build(BuildContext context) => SizedBox(
        width: double.infinity,
        height: 54,
        child: FilledButton(
          onPressed: onPressed,
          style: FilledButton.styleFrom(
            backgroundColor: brass,
            foregroundColor: ground,
            disabledBackgroundColor: hairline,
            disabledForegroundColor: muted,
            shape: RoundedRectangleBorder(
              borderRadius: BorderRadius.circular(10),
            ),
          ),
          child: Text(
            label,
            style: const TextStyle(
              fontSize: 17,
              fontWeight: FontWeight.w800,
              letterSpacing: 0.2,
            ),
          ),
        ),
      );
}
