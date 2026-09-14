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
///
/// Lit from the top and casting a warm glow: it is the one thing on a dark
/// page that should look pressable from across the room.
class PrimaryButton extends StatelessWidget {
  const PrimaryButton({
    super.key,
    required this.label,
    required this.onPressed,
    this.icon,
  });

  final String label;
  final VoidCallback? onPressed;

  /// Drawn before the label, and hidden from screen readers: the label says
  /// everything the icon does.
  final IconData? icon;

  @override
  Widget build(BuildContext context) {
    final enabled = onPressed != null;
    return DecoratedBox(
      decoration: BoxDecoration(
        borderRadius: BorderRadius.circular(12),
        gradient: enabled
            ? const LinearGradient(
                begin: Alignment.topCenter,
                end: Alignment.bottomCenter,
                colors: [Color(0xFFDDB53A), brass, Color(0xFFB08C1C)],
                stops: [0, 0.55, 1],
              )
            : null,
        color: enabled ? null : hairline,
        boxShadow: enabled
            ? [
                BoxShadow(
                  color: brass.withValues(alpha: 0.28),
                  blurRadius: 22,
                  offset: const Offset(0, 8),
                ),
              ]
            : null,
      ),
      child: SizedBox(
        width: double.infinity,
        height: 56,
        child: FilledButton(
          onPressed: onPressed,
          style: FilledButton.styleFrom(
            backgroundColor: Colors.transparent,
            foregroundColor: ground,
            disabledBackgroundColor: Colors.transparent,
            disabledForegroundColor: muted,
            shadowColor: Colors.transparent,
            shape: RoundedRectangleBorder(
              borderRadius: BorderRadius.circular(12),
            ),
          ),
          child: Row(
            mainAxisSize: MainAxisSize.min,
            children: [
              if (icon != null) ...[
                ExcludeSemantics(child: Icon(icon, size: 24)),
                const SizedBox(width: 6),
              ],
              Text(
                label,
                style: const TextStyle(
                  fontSize: 17,
                  fontWeight: FontWeight.w800,
                  letterSpacing: 0.2,
                ),
              ),
            ],
          ),
        ),
      ),
    );
  }
}

/// A raised card on the landing ground: one tone up, a hairline, soft corners.
class Panel extends StatelessWidget {
  const Panel({super.key, required this.child, this.padding});

  final Widget child;
  final EdgeInsetsGeometry? padding;

  @override
  Widget build(BuildContext context) => Container(
    width: double.infinity,
    padding: padding ?? const EdgeInsets.all(14),
    decoration: BoxDecoration(
      color: raised,
      borderRadius: BorderRadius.circular(14),
      border: Border.all(color: hairline),
    ),
    child: child,
  );
}

/// A destination: an icon, a name and one line on what is behind it.
///
/// Where [ChipButton] is a word you can tap, this is a place you can go. The
/// bottom of the landing screen is a list of places.
class Tile extends StatelessWidget {
  const Tile({
    super.key,
    required this.icon,
    required this.label,
    required this.onTap,
    this.detail,
    this.compact = false,
  });

  final IconData icon;
  final String label;
  final String? detail;
  final VoidCallback? onTap;

  /// Icon above the words instead of beside them, for tiles sharing a row.
  /// A row layout at half width wraps a two-word label onto two lines.
  final bool compact;

  @override
  Widget build(BuildContext context) {
    final enabled = onTap != null;
    final fore = enabled ? buff : muted.withValues(alpha: 0.5);
    final badge = Container(
      width: 38,
      height: 38,
      decoration: BoxDecoration(
        shape: BoxShape.circle,
        color: brass.withValues(alpha: enabled ? 0.14 : 0.06),
      ),
      child: ExcludeSemantics(
        child: Icon(
          icon,
          size: 20,
          color: enabled ? brass : muted.withValues(alpha: 0.5),
        ),
      ),
    );
    final words = Column(
      crossAxisAlignment: CrossAxisAlignment.start,
      children: [
        Text(
          label,
          style: TextStyle(
            color: fore,
            fontSize: 14.5,
            fontWeight: FontWeight.w700,
            fontFeatures: const [FontFeature.tabularFigures()],
          ),
        ),
        if (detail != null) ...[
          const SizedBox(height: 2),
          Text(
            detail!,
            maxLines: 2,
            overflow: TextOverflow.ellipsis,
            style: TextStyle(
              color: enabled ? muted : muted.withValues(alpha: 0.4),
              fontSize: 12,
              height: 1.3,
            ),
          ),
        ],
      ],
    );
    final chevron = enabled
        ? const ExcludeSemantics(
            child: Icon(Icons.chevron_right, size: 18, color: muted),
          )
        : null;

    return Material(
      color: enabled ? const Color(0xFF1C3327) : Colors.transparent,
      borderRadius: BorderRadius.circular(14),
      child: InkWell(
        onTap: onTap,
        borderRadius: BorderRadius.circular(14),
        child: Container(
          padding: const EdgeInsets.fromLTRB(14, 14, 12, 14),
          decoration: BoxDecoration(
            borderRadius: BorderRadius.circular(14),
            border: Border.all(color: hairline),
          ),
          child: compact
              ? Column(
                  crossAxisAlignment: CrossAxisAlignment.start,
                  children: [
                    Row(children: [badge, const Spacer(), ?chevron]),
                    const SizedBox(height: 12),
                    words,
                  ],
                )
              : Row(
                  children: [
                    badge,
                    const SizedBox(width: 12),
                    Expanded(child: words),
                    if (chevron != null) ...[const SizedBox(width: 6), chevron],
                  ],
                ),
        ),
      ),
    );
  }
}
