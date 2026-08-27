import 'package:dartchess/dartchess.dart';
import 'package:flutter/material.dart';

import '../../core/settings.dart';
import '../board/chess_board.dart';
import '../home/home_style.dart';

/// How a game ended, from one player's point of view.
enum Verdict { won, lost, drawn }

/// Everything a result screen and a shared image both need.
class GameResult {
  const GameResult({
    required this.verdict,
    required this.headline,
    required this.detail,
    required this.opponent,
    required this.finalPosition,
    required this.orientation,
    required this.moveCount,
    this.ratingLine,
    this.playerId,
  });

  final Verdict verdict;

  /// "You won", "Draw" — short enough to be the biggest thing on the card.
  final String headline;

  /// "by checkmate", "on time".
  final String detail;
  final String opponent;
  final Position finalPosition;
  final Side orientation;
  final int moveCount;

  /// "Blitz 1662 (+12)". Absent for unrated games.
  final String? ratingLine;
  final String? playerId;

  Color get accent => switch (verdict) {
        Verdict.won => winGreen,
        Verdict.lost => const Color(0xFFC0563F),
        Verdict.drawn => brass,
      };

  /// Something to feel, rather than only something to read.
  ///
  /// A loss gets encouragement rather than commiseration and never a joke:
  /// somebody who has just lost a close game is not in the mood, and the one
  /// thing they might want is another game.
  String get cheer => switch (verdict) {
        Verdict.won => switch (moveCount) {
            < 15 => 'That was quick.',
            < 30 => 'Cleanly done.',
            _ => 'You earned that one.',
          },
        Verdict.drawn => 'Neither of you gave an inch.',
        Verdict.lost => switch (moveCount) {
            < 15 => 'That got away early. The next one starts level.',
            < 40 => 'Close enough to learn from — take a look at the review.',
            _ => 'A long fight. Those are the ones worth reviewing.',
          },
      };
}

/// The shareable card: the position, the result, and who played it.
///
/// A separate widget from the result sheet because it is captured to an image,
/// so it must be laid out at a fixed size and carry its own colours rather than
/// inheriting whatever the screen behind it happens to have.
class ShareableResultCard extends StatelessWidget {
  const ShareableResultCard({super.key, required this.result, this.width = 720});

  final GameResult result;
  final double width;

  @override
  Widget build(BuildContext context) {
    final scale = width / 720;
    return Container(
      width: width,
      padding: EdgeInsets.all(36 * scale),
      decoration: const BoxDecoration(
        gradient: LinearGradient(
          begin: Alignment.topLeft,
          end: Alignment.bottomRight,
          colors: [ground, Color(0xFF0A1712)],
        ),
      ),
      child: Column(
        mainAxisSize: MainAxisSize.min,
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          Row(
            children: [
              Text(
                'ChessMate',
                style: TextStyle(
                  color: buff,
                  fontSize: 26 * scale,
                  fontWeight: FontWeight.w800,
                  letterSpacing: -0.8,
                ),
              ),
              const Spacer(),
              if (result.playerId case final id?)
                Text(
                  id,
                  style: TextStyle(
                    color: muted,
                    fontSize: 15 * scale,
                    fontWeight: FontWeight.w700,
                    letterSpacing: 2,
                  ),
                ),
            ],
          ),
          SizedBox(height: 22 * scale),
          Container(
            padding: EdgeInsets.all(10 * scale),
            decoration: BoxDecoration(
              color: raised,
              borderRadius: BorderRadius.circular(12 * scale),
              border: Border.all(color: hairline),
            ),
            child: AspectRatio(
              aspectRatio: 1,
              child: ChessBoard(
                position: result.finalPosition,
                orientation: result.orientation,
                palette: Settings.instance.palette,
                interactive: false,
                onMove: (_) {},
              ),
            ),
          ),
          SizedBox(height: 22 * scale),
          Row(
            crossAxisAlignment: CrossAxisAlignment.end,
            children: [
              Expanded(
                child: Column(
                  crossAxisAlignment: CrossAxisAlignment.start,
                  children: [
                    Text(
                      result.headline,
                      style: TextStyle(
                        color: result.accent,
                        fontSize: 38 * scale,
                        height: 1.05,
                        fontWeight: FontWeight.w800,
                        letterSpacing: -1,
                      ),
                    ),
                    SizedBox(height: 4 * scale),
                    Text(
                      '${result.detail} · ${result.moveCount} moves',
                      style: TextStyle(color: muted, fontSize: 16 * scale),
                    ),
                    SizedBox(height: 2 * scale),
                    Text(
                      'against ${result.opponent}',
                      style: TextStyle(color: muted, fontSize: 16 * scale),
                    ),
                  ],
                ),
              ),
              if (result.ratingLine case final line?)
                Text(
                  line,
                  style: TextStyle(
                    color: brass,
                    fontSize: 18 * scale,
                    fontWeight: FontWeight.w700,
                    fontFeatures: const [FontFeature.tabularFigures()],
                  ),
                ),
            ],
          ),
        ],
      ),
    );
  }
}
