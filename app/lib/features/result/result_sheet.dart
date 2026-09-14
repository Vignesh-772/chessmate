import 'dart:async';
import 'dart:io' as io;
import 'dart:ui' as ui;

import 'package:confetti/confetti.dart';
import 'package:flutter/material.dart';
import 'package:flutter/rendering.dart';
import 'package:path_provider/path_provider.dart';
import 'package:share_plus/share_plus.dart';

import '../../core/firebase/telemetry.dart';
import '../../core/haptics.dart';
import '../home/home_style.dart';
import 'result_card.dart';

/// What the player sees the moment a game ends.
///
/// Shown once, on a delay short enough to feel like a reaction and long enough
/// that the last move is not swallowed by it. A win gets confetti; a loss gets
/// a sentence and the review button, because the useful thing after losing is
/// finding out why.
class ResultSheet extends StatefulWidget {
  const ResultSheet({
    super.key,
    required this.result,
    this.onReview,
    this.onPlayAgain,
    this.onHome,
  });

  final GameResult result;
  final VoidCallback? onReview;
  final VoidCallback? onPlayAgain;

  /// Leaves the game for the home screen. Offered on every board, because
  /// "play again" and "review" both assume you want to stay, and after a
  /// last game of the evening neither is the answer.
  final VoidCallback? onHome;

  static Future<void> show(
    BuildContext context,
    GameResult result, {
    VoidCallback? onReview,
    VoidCallback? onPlayAgain,
    VoidCallback? onHome,
  }) =>
      showModalBottomSheet<void>(
        context: context,
        backgroundColor: raised,
        isScrollControlled: true,
        showDragHandle: true,
        builder: (_) => ResultSheet(
          result: result,
          onReview: onReview,
          onPlayAgain: onPlayAgain,
          onHome: onHome,
        ),
      );

  @override
  State<ResultSheet> createState() => _ResultSheetState();
}

class _ResultSheetState extends State<ResultSheet> {
  /// Wraps the card so it can be rasterised for sharing. The card is laid out
  /// off-screen at a fixed width, because whatever this phone happens to be is
  /// not the right size for an image somebody sends to a friend.
  final _cardKey = GlobalKey();
  late final ConfettiController _confetti;
  bool _sharing = false;

  @override
  void initState() {
    super.initState();
    _confetti = ConfettiController(duration: const Duration(seconds: 2));
    if (widget.result.verdict == Verdict.won) {
      _confetti.play();
      Haptics.heavy();
    } else {
      Haptics.light();
    }
  }

  @override
  void dispose() {
    _confetti.dispose();
    super.dispose();
  }

  /// Rasterises the card and hands it to the system share sheet.
  Future<void> _share() async {
    if (_sharing) return;
    setState(() => _sharing = true);
    try {
      final boundary = _cardKey.currentContext?.findRenderObject()
          as RenderRepaintBoundary?;
      if (boundary == null) return;

      // 2x so the image is not soft on the receiving end.
      final image = await boundary.toImage(pixelRatio: 2);
      final bytes = await image.toByteData(format: ui.ImageByteFormat.png);
      if (bytes == null) return;

      final directory = await getTemporaryDirectory();
      final file = io.File(
        '${directory.path}/chessmate-result-'
        '${DateTime.now().millisecondsSinceEpoch}.png',
      );
      await file.writeAsBytes(bytes.buffer.asUint8List(), flush: true);

      unawaited(Telemetry.log(Telemetry.gameShared, {
        'verdict': widget.result.verdict.name,
      }));
      await SharePlus.instance.share(
        ShareParams(
          files: [XFile(file.path)],
          text: '${widget.result.headline} ${widget.result.detail} '
              'on ChessMate.',
        ),
      );
    } on Object catch (error) {
      if (!mounted) return;
      ScaffoldMessenger.of(context).showSnackBar(
        SnackBar(content: Text('Could not share that: $error')),
      );
    } finally {
      if (mounted) setState(() => _sharing = false);
    }
  }

  @override
  Widget build(BuildContext context) {
    final result = widget.result;
    return Stack(
      alignment: Alignment.topCenter,
      children: [
        // Laid out but never painted on screen: this is the thing that gets
        // rasterised, at a fixed size, regardless of the phone.
        Positioned(
          left: -4000,
          child: RepaintBoundary(
            key: _cardKey,
            child: MediaQuery(
              data: const MediaQueryData(),
              child: Directionality(
                textDirection: TextDirection.ltr,
                child: ShareableResultCard(result: result),
              ),
            ),
          ),
        ),
        SafeArea(
          child: Padding(
            padding: const EdgeInsets.fromLTRB(24, 8, 24, 24),
            child: Column(
              mainAxisSize: MainAxisSize.min,
              crossAxisAlignment: CrossAxisAlignment.stretch,
              children: [
                Text(
                  result.headline,
                  textAlign: TextAlign.center,
                  style: TextStyle(
                    color: result.accent,
                    fontSize: 34,
                    height: 1.05,
                    fontWeight: FontWeight.w800,
                    letterSpacing: -1,
                  ),
                ),
                const SizedBox(height: 4),
                Text(
                  result.detail,
                  textAlign: TextAlign.center,
                  style: const TextStyle(color: muted, fontSize: 15),
                ),
                const SizedBox(height: 12),
                Text(
                  result.cheer,
                  textAlign: TextAlign.center,
                  style: const TextStyle(
                    color: buff,
                    fontSize: 14.5,
                    height: 1.4,
                  ),
                ),
                if (result.ratingLine case final line?) ...[
                  const SizedBox(height: 12),
                  Text(
                    line,
                    textAlign: TextAlign.center,
                    style: const TextStyle(
                      color: brass,
                      fontSize: 17,
                      fontWeight: FontWeight.w700,
                      fontFeatures: [FontFeature.tabularFigures()],
                    ),
                  ),
                ],
                const SizedBox(height: 22),
                Row(
                  children: [
                    if (widget.onReview != null)
                      Expanded(
                        child: OutlinedButton.icon(
                          onPressed: () {
                            Navigator.of(context).pop();
                            widget.onReview!();
                          },
                          style: OutlinedButton.styleFrom(
                            foregroundColor: buff,
                            side: const BorderSide(color: hairline),
                          ),
                          icon: const Icon(Icons.insights_outlined, size: 17),
                          label: const Text('Review'),
                        ),
                      ),
                    if (widget.onReview != null) const SizedBox(width: 10),
                    Expanded(
                      child: OutlinedButton.icon(
                        onPressed: _sharing ? null : _share,
                        style: OutlinedButton.styleFrom(
                          foregroundColor: buff,
                          side: const BorderSide(color: hairline),
                        ),
                        icon: const Icon(Icons.ios_share, size: 17),
                        label: Text(_sharing ? 'Sharing…' : 'Share'),
                      ),
                    ),
                  ],
                ),
                if (widget.onPlayAgain != null) ...[
                  const SizedBox(height: 10),
                  PrimaryButton(
                    label: 'Play again',
                    onPressed: () {
                      Navigator.of(context).pop();
                      widget.onPlayAgain!();
                    },
                  ),
                ],
                if (widget.onHome != null) ...[
                  const SizedBox(height: 6),
                  TextButton.icon(
                    onPressed: () {
                      Navigator.of(context).pop();
                      widget.onHome!();
                    },
                    style: TextButton.styleFrom(foregroundColor: buff),
                    icon: const Icon(Icons.home_outlined, size: 18),
                    label: const Text('Home'),
                  ),
                ],
              ],
            ),
          ),
        ),
        // Over everything, and ignoring pointers so it cannot eat a button.
        IgnorePointer(
          child: ConfettiWidget(
            confettiController: _confetti,
            blastDirectionality: BlastDirectionality.explosive,
            emissionFrequency: 0.05,
            numberOfParticles: 14,
            maxBlastForce: 18,
            minBlastForce: 6,
            gravity: 0.25,
            shouldLoop: false,
            colors: const [brass, winGreen, buff, Color(0xFF8FA396)],
          ),
        ),
      ],
    );
  }
}
