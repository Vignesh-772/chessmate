import 'package:flutter/material.dart';
import 'package:flutter/services.dart';
import 'package:qr_flutter/qr_flutter.dart';

import '../home/home_style.dart';

/// A join code, big enough to read across a table, with a QR beside it.
///
/// Both, not one or the other. The QR is faster when two people are in the
/// same room with two phones; the letters are the only thing that works when
/// they are not, and they are what somebody types into a message.
class ShareCode extends StatelessWidget {
  const ShareCode({
    super.key,
    required this.code,
    required this.payload,
    this.caption,
  });

  /// What a person reads and types.
  final String code;

  /// What the QR encodes. A link rather than the bare code, so scanning it
  /// with any camera app does something useful rather than showing five
  /// characters somebody then has to copy out by hand.
  final String payload;

  final String? caption;

  @override
  Widget build(BuildContext context) => Column(
        children: [
          Container(
            padding: const EdgeInsets.all(12),
            decoration: BoxDecoration(
              color: buff,
              borderRadius: BorderRadius.circular(12),
            ),
            child: QrImageView(
              data: payload,
              size: 168,
              // The darkest board colour rather than black, so the code
              // belongs to the app it came from. Contrast is well past what
              // any scanner needs.
              eyeStyle: const QrEyeStyle(
                eyeShape: QrEyeShape.square,
                color: ground,
              ),
              dataModuleStyle: const QrDataModuleStyle(
                dataModuleShape: QrDataModuleShape.square,
                color: ground,
              ),
            ),
          ),
          const SizedBox(height: 16),
          SelectableText(
            code,
            style: const TextStyle(
              color: brass,
              fontSize: 40,
              fontWeight: FontWeight.w800,
              letterSpacing: 8,
            ),
          ),
          const SizedBox(height: 8),
          Wrap(
            spacing: 8,
            alignment: WrapAlignment.center,
            children: [
              OutlinedButton.icon(
                onPressed: () {
                  Clipboard.setData(ClipboardData(text: code));
                  ScaffoldMessenger.of(context).showSnackBar(
                    const SnackBar(content: Text('Code copied')),
                  );
                },
                style: OutlinedButton.styleFrom(
                  foregroundColor: buff,
                  side: const BorderSide(color: hairline),
                ),
                icon: const Icon(Icons.copy, size: 16),
                label: const Text('Copy code'),
              ),
              OutlinedButton.icon(
                onPressed: () {
                  Clipboard.setData(ClipboardData(text: payload));
                  ScaffoldMessenger.of(context).showSnackBar(
                    const SnackBar(content: Text('Link copied')),
                  );
                },
                style: OutlinedButton.styleFrom(
                  foregroundColor: buff,
                  side: const BorderSide(color: hairline),
                ),
                icon: const Icon(Icons.link, size: 16),
                label: const Text('Copy link'),
              ),
            ],
          ),
          if (caption case final text?) ...[
            const SizedBox(height: 14),
            Text(
              text,
              textAlign: TextAlign.center,
              style: const TextStyle(color: muted, fontSize: 12.5, height: 1.4),
            ),
          ],
        ],
      );
}

/// Where a shared code points.
///
/// A real https link rather than a custom scheme, so it opens something even
/// on a phone without the app: a custom scheme on a device without a handler
/// produces an error page, which is a poor first impression for somebody being
/// invited to play.
abstract final class JoinLinks {
  static const _host = 'https://chessmate.vickyapp.in';

  static String room(String code) => '$_host/room/$code';
  static String arena(String code) => '$_host/arena/$code';

  /// The code inside a link, or the string itself if it is already a code.
  ///
  /// Somebody pasting into the join box will paste whichever they were sent,
  /// and refusing the link would be pedantry.
  static String? codeFrom(String input) {
    final trimmed = input.trim();
    if (trimmed.isEmpty) return null;
    final segment = trimmed.split('/').last.split('?').first;
    final code = segment.toUpperCase();
    return RegExp(r'^[A-Z0-9]{4,8}$').hasMatch(code) ? code : null;
  }
}
