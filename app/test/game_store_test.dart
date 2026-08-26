import 'package:chessmate/core/storage/game_store.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:shared_preferences/shared_preferences.dart';

LocalGame game(String id, {bool synced = false}) => LocalGame(
      id: id,
      opponent: 'computer',
      level: 3,
      outcome: 'win',
      termination: 'checkmate',
      moves: const ['e2e4', 'e7e5'],
      playedWhite: true,
      playedAt: DateTime(2026, 5, 1),
      synced: synced,
    );

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();

  setUp(() {
    SharedPreferences.setMockInitialValues({});
    GameStore.instance.resetForTesting();
  });

  group('the game in progress', () {
    test('survives a restart', () async {
      final store = GameStore.instance;
      await store.load();
      await store.saveInProgress(
        SavedGame(
          level: 4,
          playedWhite: false,
          moves: const ['e2e4', 'c7c5', 'g1f3'],
          savedAt: DateTime(2026, 5, 1, 9),
        ),
      );

      // A fresh process reads what the last one wrote.
      store.resetForTesting();
      await store.load();

      final resumed = store.inProgress;
      expect(resumed, isNotNull);
      expect(resumed!.level, 4);
      expect(resumed.playedWhite, isFalse);
      expect(resumed.moves, ['e2e4', 'c7c5', 'g1f3']);
      expect(resumed.moveCount, 2, reason: 'three plies is two moves');
    });

    test('finishing a game clears it', () async {
      // Otherwise the app offers to resume a game that is already over.
      final store = GameStore.instance;
      await store.load();
      await store.saveInProgress(
        SavedGame(
          level: 1,
          playedWhite: true,
          moves: const ['e2e4'],
          savedAt: DateTime(2026, 5, 1),
        ),
      );
      await store.recordFinished(game('a'));

      expect(store.inProgress, isNull);
      expect(store.finished.length, 1);
    });

    test('an unreadable save is dropped rather than fatal', () async {
      // A saved game we cannot parse must not stop the app starting.
      SharedPreferences.setMockInitialValues({
        'game_in_progress': 'not json',
        'games_finished': 'also not json',
      });
      GameStore.instance.resetForTesting();
      await GameStore.instance.load();

      expect(GameStore.instance.inProgress, isNull);
      expect(GameStore.instance.finished, isEmpty);
    });
  });

  group('finished games', () {
    test('are kept newest first and survive a restart', () async {
      final store = GameStore.instance;
      await store.load();
      await store.recordFinished(game('first'));
      await store.recordFinished(game('second'));

      store.resetForTesting();
      await store.load();
      expect([for (final g in store.finished) g.id], ['second', 'first']);
    });

    test('only the unsynced ones are offered for upload', () async {
      final store = GameStore.instance;
      await store.load();
      await store.recordFinished(game('a'));
      await store.recordFinished(game('b'));
      expect(store.unsynced.length, 2);

      await store.markSynced(['a']);
      expect([for (final g in store.unsynced) g.id], ['b']);

      // And that survives a restart, so a game is not uploaded twice.
      store.resetForTesting();
      await store.load();
      expect([for (final g in store.unsynced) g.id], ['b']);
    });

    test('the wire form leaves local bookkeeping behind', () async {
      final wire = game('a', synced: true).toWire();
      expect(wire.containsKey('synced'), isFalse);
      expect(wire['moves'], 'e2e4 e7e5');
      expect(wire['ply_count'], 2);
    });
  });
}
