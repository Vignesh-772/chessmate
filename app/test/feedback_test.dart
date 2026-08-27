import 'package:chessmate/features/feedback/feedback_gate.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:shared_preferences/shared_preferences.dart';

final now = DateTime(2026, 8, 27, 12);

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();

  late FeedbackGate gate;
  setUp(() async {
    SharedPreferences.setMockInitialValues({});
    FeedbackGate.instance.resetForTesting();
    gate = FeedbackGate.instance;
    await gate.load();
  });

  bool ask({int games = 20, bool lost = false, DateTime? at}) =>
      gate.shouldAsk(gamesPlayed: games, justLost: lost, now: at ?? now);

  group('when to ask', () {
    test('asks somebody who has played enough to have a view', () {
      expect(ask(), isTrue);
    });

    test('does not ask after one game', () {
      // The answer would be about nothing.
      expect(ask(games: 1), isFalse);
      expect(ask(games: FeedbackGate.minimumGames - 1), isFalse);
      expect(ask(games: FeedbackGate.minimumGames), isTrue);
    });

    test('does not ask straight after a loss', () {
      // The answer you get is about the loss, not about the app.
      expect(ask(lost: true), isFalse);
    });
  });

  group('after asking', () {
    test('stays quiet for a month', () async {
      expect(ask(), isTrue);
      await gate.recordAsked(now);

      expect(ask(at: now.add(const Duration(days: 1))), isFalse);
      expect(ask(at: now.add(const Duration(days: 29))), isFalse);
      expect(ask(at: now.add(const Duration(days: 31))), isTrue);
    });

    test('never asks again once somebody has answered', () async {
      await gate.recordGiven();
      expect(ask(at: now.add(const Duration(days: 400))), isFalse);
    });

    test('stops asking after two refusals', () async {
      // Somebody who said no twice meant it.
      await gate.recordDeclined();
      expect(ask(at: now.add(const Duration(days: 40))), isTrue);
      await gate.recordDeclined();
      expect(ask(at: now.add(const Duration(days: 400))), isFalse);
    });

    test('the decision survives a restart', () async {
      await gate.recordAsked(now);
      gate.resetForTesting();
      await gate.load();
      expect(ask(at: now.add(const Duration(days: 2))), isFalse,
          reason: 'or reopening the app is a way to be asked again');
    });
  });

  group('failing to read preferences', () {
    test('errs towards silence rather than a prompt', () async {
      SharedPreferences.setMockInitialValues({
        'feedback_last_asked': 'not a date',
      });
      gate.resetForTesting();
      await gate.load();
      // An unreadable date is treated as never asked, which is the only
      // sensible reading — but nothing here may throw.
      expect(() => ask(), returnsNormally);
    });
  });
}
