// Verifies dartchess against the same corpus the server is held to.
//
// ChessMate runs two chess implementations on purpose (docs/adr/0003): shakmaty
// on the server, dartchess in the client. The client's rules are UI affordances
// only — the server is authoritative — so a divergence shows up as the board
// offering a move the server then rejects. That is a bad moment rather than a
// cheat, but it is still a bug, and this is what catches it before a player does.
//
// The corpus is generated from the server's implementation. See
// conformance/positions.json for the positions and why each one is there.

import 'dart:convert';
// Prefixed: dartchess exports `File` for the a-h board file, which shadows
// dart:io's File.
import 'dart:io' as io;

import 'package:dartchess/dartchess.dart';
import 'package:flutter_test/flutter_test.dart';

/// Squares a king can only ever reach by castling.
///
/// dartchess reports castling in the Chess960 style, as a move onto the rook's
/// own square (e1h1), and `makeLegalMoves` adds the standard form (e1g1)
/// alongside it. shakmaty's `CastlingMode::Standard` emits only the standard
/// form, so the Chess960 duplicates are dropped here. This is safe because a
/// king one square from e1 can never reach a1 or h1 by any other means.
bool _isRookSquareCastle(Square from, Square to) {
  if (from == Square.e1) return to == Square.a1 || to == Square.h1;
  if (from == Square.e8) return to == Square.a8 || to == Square.h8;
  return false;
}

/// Every legal move in the position, in sorted UCI, matching what the server
/// would produce for the same FEN.
List<String> legalMovesUci(Chess pos) {
  final out = <String>[];
  final kingSquare = pos.board.kingOf(pos.turn);

  makeLegalMoves(pos, includeAlternateCastlingMoves: true).forEach((from, tos) {
    final role = pos.board.roleAt(from);
    for (final to in tos) {
      if (role == Role.king &&
          from == kingSquare &&
          _isRookSquareCastle(from, to)) {
        continue;
      }
      // dartchess reports a promoting pawn as a single from/to pair. UCI names
      // the piece, so one destination is four distinct moves.
      final reachesLastRank = to.value >= 56 || to.value < 8;
      if (role == Role.pawn && reachesLastRank) {
        for (final piece in const [
          Role.queen,
          Role.rook,
          Role.bishop,
          Role.knight,
        ]) {
          out.add(NormalMove(from: from, to: to, promotion: piece).uci);
        }
      } else {
        out.add(NormalMove(from: from, to: to).uci);
      }
    }
  });

  out.sort();
  return out;
}

/// Mirrors `chess_core::Status::label`, including its precedence: checkmate and
/// stalemate are decided before insufficient material.
///
/// Repetition and the seventy-five-move rule are absent because neither side
/// can know them from a FEN alone. If a corpus case ever expects one, this
/// function is what needs extending — the failure will say so.
String statusLabel(Chess pos) {
  if (pos.isCheckmate) {
    return pos.turn == Side.white ? 'checkmate_black' : 'checkmate_white';
  }
  if (pos.isStalemate) return 'stalemate';
  if (pos.isInsufficientMaterial) return 'insufficient_material';
  return 'ongoing';
}

void main() {
  final file = io.File('../conformance/corpus.json');
  final corpus = jsonDecode(file.readAsStringSync()) as Map<String, dynamic>;
  final cases = (corpus['cases'] as List).cast<Map<String, dynamic>>();

  group('dartchess agrees with the server on', () {
    test('a non-empty corpus being present at all', () {
      expect(cases, isNotEmpty,
          reason: 'run: cargo run -p chess-core --example gen_corpus');
    });

    for (final c in cases) {
      final name = c['name'] as String;
      final why = c['why'] as String;

      test(name, () {
        final pos = Chess.fromSetup(Setup.parseFen(c['fen'] as String));

        expect(statusLabel(pos), c['status'], reason: why);

        final expected = (c['legal_moves_uci'] as List).cast<String>();
        final actual = legalMovesUci(pos);

        // Report the difference rather than two long lists.
        final missing = expected.where((m) => !actual.contains(m)).toList();
        final extra = actual.where((m) => !expected.contains(m)).toList();
        expect(
          actual,
          expected,
          reason: '$why\n'
              'dartchess offers ${actual.length} moves, the server says '
              '${expected.length}.\n'
              'dartchess is missing: $missing\n'
              'dartchess wrongly allows: $extra',
        );
      });
    }
  });
}
