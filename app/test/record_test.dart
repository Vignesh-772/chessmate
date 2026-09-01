import 'package:chessmate/features/analysis/game_analyser.dart';
import 'package:chessmate/features/analysis/move_quality.dart';
import 'package:chessmate/core/storage/game_store.dart';
import 'package:chessmate/features/history/history.dart';
import 'package:chessmate/features/record/game_review.dart';
import 'package:chessmate/features/record/player_record.dart';
import 'package:chessmate/features/record/record_page.dart';
import 'package:dartchess/dartchess.dart';
import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:shared_preferences/shared_preferences.dart';

final _now = DateTime(2026, 9, 1, 12);

HistoryEntry game({
  required String id,
  String outcome = 'win',
  bool white = true,
  String kind = 'computer',
  String termination = 'checkmate',
  int plyCount = 40,
  Duration ago = const Duration(days: 1),
}) =>
    HistoryEntry(
      id: id,
      kind: kind,
      opponent: 'Somebody',
      outcome: outcome,
      termination: termination,
      timeControl: null,
      level: 3,
      ratingDelta: null,
      playedWhite: white,
      plyCount: plyCount,
      moves: const ['e2e4', 'e7e5'],
      playedAt: _now.subtract(ago),
    );

MoveAssessment move({
  required Side mover,
  required int before,
  required int after,
  MoveQuality quality = MoveQuality.good,
}) =>
    MoveAssessment(
      ply: 0,
      move: NormalMove.fromUci('e2e4'),
      san: 'e4',
      mover: mover,
      quality: quality,
      scoreBefore: before,
      scoreAfter: after,
      bestMove: null,
      bestSan: null,
    );

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();

  setUp(() async {
    SharedPreferences.setMockInitialValues({});
    ReviewStore.instance.resetForTesting();
    GameStore.instance.resetForTesting();
  });

  group('a tally', () {
    test('scores a draw as half, the way chess always has', () {
      // A player who draws every game has scored 50%, not 0%. Getting this
      // wrong makes a solid defensive player look like a losing one.
      const drawn = Tally(draws: 4);
      expect(drawn.score, 0.5);
      expect(drawn.played, 4);

      const mixed = Tally(wins: 1, draws: 2, losses: 1);
      expect(mixed.score, 0.5);
    });

    test('an empty tally scores nothing rather than dividing by zero', () {
      expect(const Tally().score, 0);
    });
  });

  group('a month of games', () {
    test('ignores anything older than the window', () {
      // The window is the whole point: a lifetime average answers "how good am
      // I", which barely moves. Thirty days answers "am I getting better".
      final record = PlayerRecord.from(
        [
          game(id: 'recent'),
          game(id: 'ancient', ago: const Duration(days: 45)),
        ],
        now: _now,
      );
      expect(record.overall.played, 1);
    });

    test('splits by colour, because that is where a weakness hides', () {
      // Three each: two games with a colour is not a trend, and the headline
      // refuses to draw one from it.
      final record = PlayerRecord.from(
        [
          game(id: '1', outcome: 'win', white: true),
          game(id: '2', outcome: 'win', white: true),
          game(id: '3', outcome: 'win', white: true),
          game(id: '4', outcome: 'loss', white: false),
          game(id: '5', outcome: 'loss', white: false),
          game(id: '6', outcome: 'loss', white: false),
        ],
        now: _now,
      );

      expect(record.asWhite.wins, 3);
      expect(record.asBlack.losses, 3);
      expect(record.headline, contains('better with White'));
    });

    test('counts a streak from the most recent game backwards', () {
      // Which is the direction a player thinks about it.
      final record = PlayerRecord.from(
        [
          game(id: '1', outcome: 'win', ago: const Duration(days: 1)),
          game(id: '2', outcome: 'win', ago: const Duration(days: 2)),
          game(id: '3', outcome: 'loss', ago: const Duration(days: 3)),
          game(id: '4', outcome: 'win', ago: const Duration(days: 4)),
        ],
        now: _now,
      );

      expect(record.currentStreak, 2, reason: 'the run ends at the loss');
      expect(record.bestRun, 2);
    });

    test('a losing run reads as a negative streak', () {
      final record = PlayerRecord.from(
        [
          game(id: '1', outcome: 'loss', ago: const Duration(days: 1)),
          game(id: '2', outcome: 'loss', ago: const Duration(days: 2)),
          game(id: '3', outcome: 'loss', ago: const Duration(days: 3)),
        ],
        now: _now,
      );
      expect(record.currentStreak, -3);
      expect(record.headline, contains('run of 3 losses'));
    });

    test('says nothing at all rather than something thin', () {
      // Two games is not a trend, and a headline drawn from two games teaches
      // people to ignore the headline.
      final record = PlayerRecord.from([game(id: '1')], now: _now);
      expect(record.headline, isNull);
    });
  });

  group('accuracy', () {
    test('a move that gives nothing away is perfect', () {
      expect(moveAccuracy(scoreBefore: 50, scoreAfter: 50), 100);
    });

    test('a move that improves the position is not more than perfect', () {
      expect(moveAccuracy(scoreBefore: 0, scoreAfter: 400), 100);
    });

    test('falls off steeply through the range where a game turns', () {
      final small = moveAccuracy(scoreBefore: 20, scoreAfter: 0);
      final ruinous = moveAccuracy(scoreBefore: 300, scoreAfter: -300);

      expect(small, greaterThan(90),
          reason: 'the gap between a good move and the best one is not '
              'something a player can act on');
      expect(ruinous, lessThan(50));
      expect(ruinous, greaterThanOrEqualTo(0));
    });

    test('is only ever the reviewed player\'s own moves', () {
      // Averaging in the opponent's blunders makes a game against somebody
      // having a bad day look like a good game by you.
      final review = GameReview.of(
        'g1',
        [
          move(mover: Side.white, before: 0, after: 0),
          move(
            mover: Side.black,
            before: 0,
            after: -900,
            quality: MoveQuality.blunder,
          ),
        ],
        Side.white,
      )!;

      expect(review.accuracy, 100);
      expect(review.blunders, 0);
      expect(review.moves, 1);
    });

    test('a game where the player never moved is not a review', () {
      expect(
        GameReview.of('g1', [move(mover: Side.black, before: 0, after: 0)],
            Side.white),
        isNull,
      );
    });
  });

  group('the review store', () {
    test('keeps a review and hands it back', () async {
      final store = ReviewStore.instance;
      await store.save(
        GameReview(
          gameId: 'g1',
          accuracy: 80,
          blunders: 1,
          mistakes: 0,
          inaccuracies: 2,
          moves: 30,
          reviewedAt: _now,
        ),
        now: _now,
      );

      expect(store.forGame('g1')?.accuracy, 80);
    });

    test('replaces an earlier review of the same game', () async {
      // Re-reviewing is not an error: a deeper search gives a different answer
      // and the newest one is the one to keep. Two rows would double-count the
      // game in every average.
      final store = ReviewStore.instance;
      for (final accuracy in [70.0, 90.0]) {
        await store.save(
          GameReview(
            gameId: 'g1',
            accuracy: accuracy,
            blunders: 0,
            mistakes: 0,
            inaccuracies: 0,
            moves: 10,
            reviewedAt: _now,
          ),
          now: _now,
        );
      }

      expect(store.all.length, 1);
      expect(store.forGame('g1')?.accuracy, 90);
    });

    test('drops reviews once they fall out of the window', () async {
      final store = ReviewStore.instance;
      await store.save(
        GameReview(
          gameId: 'old',
          accuracy: 50,
          blunders: 0,
          mistakes: 0,
          inaccuracies: 0,
          moves: 10,
          reviewedAt: _now.subtract(const Duration(days: 40)),
        ),
        now: _now,
      );
      expect(store.all, isEmpty);
    });
  });

  group('accuracy in a record', () {
    test('weights a long game more than a short one', () {
      // A forty-move game says more about how somebody plays than a four-move
      // one, and a flat mean lets one disaster swamp a month.
      final record = PlayerRecord.from(
        [game(id: 'long'), game(id: 'short')],
        reviews: [
          GameReview(
            gameId: 'long',
            accuracy: 90,
            blunders: 0,
            mistakes: 0,
            inaccuracies: 0,
            moves: 40,
            reviewedAt: _now,
          ),
          GameReview(
            gameId: 'short',
            accuracy: 40,
            blunders: 1,
            mistakes: 0,
            inaccuracies: 0,
            moves: 4,
            reviewedAt: _now,
          ),
        ],
        now: _now,
      );

      expect(record.accuracy, closeTo(85.5, 0.5));
      expect(record.reviewed, 2);
      expect(record.blunders, 1);
    });

    test('an unreviewed game is absent rather than counted as zero', () {
      // Otherwise reviewing a game looks like it lowered your accuracy.
      final record = PlayerRecord.from(
        [game(id: 'reviewed'), game(id: 'not')],
        reviews: [
          GameReview(
            gameId: 'reviewed',
            accuracy: 88,
            blunders: 0,
            mistakes: 0,
            inaccuracies: 0,
            moves: 20,
            reviewedAt: _now,
          ),
        ],
        now: _now,
      );

      expect(record.accuracy, 88);
      expect(record.reviewed, 1);
      expect(record.overall.played, 2);
    });

    test('a review of a game outside the window does not count', () {
      final record = PlayerRecord.from(
        [game(id: 'old', ago: const Duration(days: 40))],
        reviews: [
          GameReview(
            gameId: 'old',
            accuracy: 10,
            blunders: 9,
            mistakes: 0,
            inaccuracies: 0,
            moves: 30,
            reviewedAt: _now,
          ),
        ],
        now: _now,
      );
      expect(record.accuracy, isNull);
    });
  });

  group('the record screen', () {
    testWidgets('says what is missing rather than showing zeroes',
        (tester) async {
      await tester.pumpWidget(MaterialApp(home: RecordPage(now: () => _now)));
      await tester.pumpAndSettle();

      expect(find.textContaining('Nothing in the last 30 days'), findsOneWidget);
    });

    testWidgets('explains why there is no accuracy yet', (tester) async {
      // A blank where a number should be reads as a bug. This is a choice, and
      // the screen says so.
      SharedPreferences.setMockInitialValues({
        'games_finished': '[{"id":"a","opponent":"computer","level":3,'
            '"outcome":"win","termination":"checkmate","moves":"e2e4 e7e5",'
            '"ply_count":2,"played_white":true,'
            '"played_at":"2026-08-31T12:00:00Z","synced":false}]',
      });
      // The store caches after its first load, so the values above only take
      // effect once it is told to forget.
      GameStore.instance.resetForTesting();

      await tester.pumpWidget(MaterialApp(home: RecordPage(now: () => _now)));
      await tester.pumpAndSettle();

      expect(find.textContaining('1 game in 30 days'), findsOneWidget);
      expect(find.textContaining('Review a finished game'), findsOneWidget);
    });
  });
}
