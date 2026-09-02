import 'dart:convert';

import 'package:chessmate/core/config/app_config.dart';
import 'package:chessmate/core/config/config_client.dart';
import 'package:chessmate/core/storage/game_store.dart';
import 'package:chessmate/features/history/history.dart';
import 'package:chessmate/features/history/history_page.dart';
import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:http/testing.dart';
import 'package:http/http.dart' as http;
import 'package:shared_preferences/shared_preferences.dart';

import 'feature_flags_test.dart' show configWith;

LocalGame local(
  String id, {
  String opponent = 'computer',
  int? level = 3,
  bool synced = false,
  DateTime? at,
}) =>
    LocalGame(
      id: id,
      opponent: opponent,
      level: level,
      outcome: 'win',
      termination: 'checkmate',
      moves: const ['e2e4', 'e7e5', 'd1h5', 'b8c6', 'f1c4', 'g8f6', 'h5f7'],
      playedWhite: true,
      playedAt: at ?? DateTime(2026, 5, 1),
      synced: synced,
    );

Map<String, dynamic> serverRow(String id, {String kind = 'online'}) => {
      'id': id,
      'kind': kind,
      'opponent': 'Somebody',
      'outcome': 'loss',
      'termination': 'resignation',
      'time_control': '3+2',
      'rating_delta': -8,
      'played_white': false,
      'ply_count': 40,
      'moves': 'e2e4 e7e5',
      'played_at': DateTime(2026, 6, 1).toUtc().toIso8601String(),
    };

HistoryClient clientReturning(List<Map<String, dynamic>> rows) => HistoryClient(
      baseUrl: 'https://example.invalid',
      accessToken: 'token',
      httpClient: MockClient((_) async => http.Response(jsonEncode(rows), 200)),
    );

HistoryClient get failingClient => HistoryClient(
      baseUrl: 'https://example.invalid',
      accessToken: 'token',
      httpClient: MockClient((_) async => throw Exception('offline')),
    );

Future<void> givenLocal(List<LocalGame> games) async {
  SharedPreferences.setMockInitialValues({
    'games_finished': jsonEncode([for (final g in games) g.toJson()]),
  });
  GameStore.instance.resetForTesting();
}

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();

  setUp(() async {
    SharedPreferences.setMockInitialValues({});
    GameStore.instance.resetForTesting();
  });

  group('a game recorded on this device', () {
    test('reads the way the server would have described it', () {
      // The two mappings have to agree, or a game changes how it reads on the
      // day it syncs — a different opponent, a different badge — for no reason
      // the player can see.
      final computer = HistoryEntry.fromLocal(local('a'));
      expect(computer.kind, 'computer');
      expect(computer.opponent, 'Level 3');
      expect(computer.tag, 'Computer');
      expect(computer.ratingDelta, isNull,
          reason: 'only online games move a rating');

      final hotSeat =
          HistoryEntry.fromLocal(local('b', opponent: 'hot_seat', level: null));
      expect(hotSeat.kind, 'hot_seat');
      expect(hotSeat.opponent, 'Two players');

      final unknownLevel =
          HistoryEntry.fromLocal(local('c', level: null));
      expect(unknownLevel.opponent, 'Computer',
          reason: 'a game with no level recorded still had an opponent');
    });

    test('carries its moves, so it opens for review with no server', () {
      final entry = HistoryEntry.fromLocal(local('a'));
      expect(entry.moves.length, 7);
      expect(entry.moveCount, 4, reason: 'seven plies is four moves');
    });
  });

  group('the games list', () {
    test('shows this device\'s games with no account at all', () async {
      // The whole gap: a player who never signs in finishes games against the
      // computer, every one of them saved on the phone, and used to have no
      // way to see a single one.
      await givenLocal([local('a'), local('b')]);
      final games = await allGames();
      expect(games, isNotNull);
      expect(games!.map((g) => g.id), ['a', 'b']);
    });

    test('folds the server\'s copy in on top of the local one', () async {
      await givenLocal([local('a'), local('b', at: DateTime(2026, 4, 1))]);
      final games = await allGames(
        client: clientReturning([serverRow('online-1')]),
      );

      expect(games!.map((g) => g.id), ['online-1', 'a', 'b'],
          reason: 'newest first, wherever the game came from');
    });

    test('counts a synced game once', () async {
      // A local game that has been uploaded comes back from both sides under
      // the id this device chose. Two rows for one game is the bug this
      // guards.
      await givenLocal([local('shared', synced: true)]);
      final games = await allGames(
        client: clientReturning([serverRow('shared', kind: 'computer')]),
      );

      expect(games!.length, 1);
      expect(games.single.termination, 'resignation',
          reason: 'the server row wins: it is the same game plus whatever the '
              'server knows that this device does not');
    });

    test('keeps showing local games when the server cannot be reached',
        () async {
      // Offline play does not stop working because the network did.
      await givenLocal([local('a')]);
      final games = await allGames(client: failingClient);
      expect(games?.map((g) => g.id), ['a']);
    });

    test('reports failure only when there is nothing of its own to show',
        () async {
      final games = await allGames(client: failingClient);
      expect(games, isNull,
          reason: 'an empty shelf and a failed request are different things, '
              'and the screen says different things about them');
    });
  });

  group('the games screen', () {
    Future<void> pump(WidgetTester tester, {ConfigClient? config}) async {
      await tester.pumpWidget(
        MaterialApp(home: HistoryPage(config: config)),
      );
      await tester.pumpAndSettle();
    }

    testWidgets('opens without a client and lists what is on the device',
        (tester) async {
      await givenLocal([local('a')]);
      await pump(tester);

      expect(find.text('Level 3'), findsOneWidget);
      expect(find.text('No games yet'), findsNothing);
    });

    testWidgets('a row is a record rather than a control with review off',
        (tester) async {
      // A tappable row that opens nothing is worse than one that does not
      // invite the tap.
      // configWith reads its document out of the same mock preferences, so it
      // has to be built before the games are put there.
      final config = await configWith(flags: {Feature.analysis: false});
      await givenLocal([local('a')]);
      await pump(tester, config: config);

      final row = tester.widget<InkWell>(find.ancestor(
        of: find.text('Level 3'),
        matching: find.byType(InkWell),
      ));
      expect(row.onTap, isNull);
    });

    testWidgets('and is tappable when review is on', (tester) async {
      final config = await configWith(flags: {});
      await givenLocal([local('a')]);
      await pump(tester, config: config);

      final row = tester.widget<InkWell>(find.ancestor(
        of: find.text('Level 3'),
        matching: find.byType(InkWell),
      ));
      expect(row.onTap, isNotNull);
    });
  });
}
