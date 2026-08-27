import 'package:chessmate/core/chess/clock.dart';
import 'package:dartchess/dartchess.dart';
import 'package:flutter_test/flutter_test.dart';

final start = DateTime(2026, 5, 1, 12);

GameClock clock({int minutes = 5, int increment = 3}) => GameClock(
      initial: Duration(minutes: minutes),
      increment: Duration(seconds: increment),
      startedAt: start,
    );

void main() {
  group('the running side', () {
    test('counts down and the idle side does not', () {
      final c = clock();
      final now = start.add(const Duration(seconds: 30));
      expect(c.remaining(Side.white, now), const Duration(minutes: 4, seconds: 30));
      expect(c.remaining(Side.black, now), const Duration(minutes: 5),
          reason: 'black is not on move');
    });

    test('never goes below zero', () {
      final c = clock(minutes: 1);
      final now = start.add(const Duration(minutes: 5));
      expect(c.remaining(Side.white, now), Duration.zero);
    });
  });

  group('moving', () {
    test('adds the increment and hands over', () {
      final c = clock();
      final now = start.add(const Duration(seconds: 10));
      expect(c.onMove(now), isTrue);
      expect(c.turn, Side.black);
      expect(
        c.remaining(Side.white, now),
        const Duration(minutes: 4, seconds: 53),
        reason: 'five minutes, less ten seconds, plus three',
      );
    });

    test('is refused once the flag has fallen', () {
      final c = clock(minutes: 1);
      final tooLate = start.add(const Duration(minutes: 2));
      expect(c.onMove(tooLate), isFalse);
      expect(c.turn, Side.white, reason: 'the clock is left for the caller');
    });
  });

  group('flagging', () {
    test('names the side that ran out, and only when it has', () {
      final c = clock(minutes: 1);
      expect(c.flagged(start.add(const Duration(seconds: 59))), isNull);
      expect(c.flagged(start.add(const Duration(minutes: 1))), Side.white);
    });
  });

  group('pausing', () {
    test('stops the clock, and resuming does not charge for the gap', () {
      // Otherwise pausing is either a way to think for free, or a way to come
      // back to a game you have already lost on time. Both are bugs.
      final c = clock();
      final paused = start.add(const Duration(seconds: 20));
      c.pause(paused);

      final muchLater = start.add(const Duration(minutes: 10));
      expect(
        c.remaining(Side.white, muchLater),
        const Duration(minutes: 4, seconds: 40),
        reason: 'the clock did not run while paused',
      );
      expect(c.flagged(muchLater), isNull);

      c.resume(muchLater);
      expect(
        c.remaining(Side.white, muchLater.add(const Duration(seconds: 5))),
        const Duration(minutes: 4, seconds: 35),
      );
    });

    test('pausing twice is not cumulative', () {
      final c = clock();
      final at20 = start.add(const Duration(seconds: 20));
      c.pause(at20);
      c.pause(start.add(const Duration(seconds: 40)));
      expect(c.remaining(Side.white, at20),
          const Duration(minutes: 4, seconds: 40));
    });
  });

  group('parsing', () {
    test('reads the usual forms', () {
      expect(GameClock.parse('5+3', startedAt: start)?.initial,
          const Duration(minutes: 5));
      expect(GameClock.parse('5+3', startedAt: start)?.increment,
          const Duration(seconds: 3));
      expect(GameClock.parse('10+0', startedAt: start)?.increment,
          Duration.zero);
    });

    test('refuses a control with no time in it at all', () {
      expect(GameClock.parse('0+0', startedAt: start), isNull);
      expect(GameClock.parse('nonsense', startedAt: start), isNull);
      expect(GameClock.parse('', startedAt: start), isNull);
    });
  });

  group('formatting', () {
    test('shows tenths only when they start to matter', () {
      expect(formatClock(const Duration(minutes: 4, seconds: 7)), '4:07');
      expect(formatClock(const Duration(minutes: 12)), '12:00');
      expect(formatClock(const Duration(seconds: 9, milliseconds: 400)), '9.4');
      expect(formatClock(Duration.zero), '0:00');
      expect(formatClock(const Duration(seconds: -5)), '0:00');
    });
  });
}
