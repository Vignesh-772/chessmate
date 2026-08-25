// Derives puzzle solutions from the engine and writes assets/puzzles.json.
//
//   dart run tool/generate_puzzles.dart
//
// Positions are hand-authored in tool/puzzle_positions.json; solutions are not.
// A position only becomes a puzzle if the engine finds one move clearly better
// than every alternative — otherwise it is not a puzzle, it is a position, and
// marking a reasonable move wrong is the fastest way to lose a player's trust.

import 'dart:convert';
// Prefixed: dartchess exports `File` for the a-h board file, which shadows
// dart:io's File. See CLAUDE.md.
import 'dart:io' as io;

import 'package:chessmate/core/chess/moves.dart';
import 'package:chessmate/features/engine/dart_engine.dart';
import 'package:chessmate/features/engine/engine_adapter.dart';
import 'package:dartchess/dartchess.dart';

/// How much better the solution must be than the runner-up, in centipawns.
/// Below this there is more than one good move and the position is unsuitable.
const _requiredMargin = 250;

Future<void> main() async {
  final authored = jsonDecode(
    io.File('tool/puzzle_positions.json').readAsStringSync(),
  ) as List<dynamic>;

  final engine = DartEngine();
  final puzzles = <Map<String, dynamic>>[];
  final rejected = <String>[];

  for (final entry in authored.cast<Map<String, dynamic>>()) {
    final fen = entry['fen'] as String;
    final position = Chess.fromSetup(Setup.parseFen(fen));

    final result = await engine.search(
      position,
      limits: const SearchLimits(depth: 5),
      multiPv: 99,
    );

    if (result.ranked.length < 2) {
      rejected.add('${entry['name']}: fewer than two legal moves');
      continue;
    }

    final best = result.ranked.first;
    final margin = best.score - result.ranked[1].score;
    if (margin < _requiredMargin) {
      rejected.add('${entry['name']}: only $margin ahead of the next move');
      continue;
    }

    puzzles.add({
      'name': entry['name'],
      'theme': entry['theme'],
      'hint': entry['hint'],
      'fen': fen,
      'side_to_move': position.turn == Side.white ? 'white' : 'black',
      'solution': best.move.uci,
      'solution_san': position.makeSan(best.move).$2,
      'margin': margin,
      'mate_in': best.mateIn,
      'legal_move_count': legalMoves(position).length,
    });
  }

  io.File('assets/puzzles.json').writeAsStringSync(
    '${const JsonEncoder.withIndent('  ').convert({
          'generated_by': 'dart run tool/generate_puzzles.dart',
          'required_margin_centipawns': _requiredMargin,
          'puzzles': puzzles,
        })}\n',
  );

  io.stdout.writeln('wrote ${puzzles.length} puzzles');
  for (final r in rejected) {
    io.stdout.writeln('  rejected — $r');
  }
}
