import 'package:chessmate/core/config/app_config.dart';
import 'package:chessmate/core/config/config_client.dart';
import 'package:chessmate/core/settings.dart';
import 'package:chessmate/features/board/chess_board.dart';
import 'package:chessmate/features/engine/dart_engine.dart';
import 'package:chessmate/features/engine/difficulty.dart';
import 'package:chessmate/features/eval/eval_bar.dart';
import 'package:chessmate/features/play_offline/hot_seat_page.dart';
import 'package:chessmate/features/play_offline/play_computer_page.dart';
import 'package:dartchess/dartchess.dart';
import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:shared_preferences/shared_preferences.dart';

import 'feature_flags_test.dart' show configWith;

/// Pumps a few frames without letting the bar's debounce fire, which is all
/// these tests need: whether the bar is on screen is decided at `initState`,
/// long before any search would run.
Future<void> settle(WidgetTester tester) async {
  for (var i = 0; i < 3; i++) {
    await tester.pump(const Duration(milliseconds: 10));
  }
}

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();

  setUp(() async {
    SharedPreferences.setMockInitialValues({});
    await Settings.instance.load();
  });

  group('the evaluation bar reaches every board', () {
    testWidgets('including two players on one phone', (tester) async {
      // It was on the computer board and the online board and not this one,
      // purely because this screen was written before the bar existed. Both
      // players look at the same screen here, so there is no side to give an
      // advantage to — the only reason the bar is ever withheld.
      await tester.pumpWidget(const MaterialApp(home: HotSeatPage()));
      await settle(tester);

      expect(find.byType(EvalBar), findsOneWidget);
    });

    testWidgets('and the computer board', (tester) async {
      await tester.pumpWidget(MaterialApp(
        home: PlayComputerPage(
          level: DifficultyLadder.defaults().byLevel(1),
          playerSide: Side.white,
          engine: DartEngine(),
          humanLikePacing: false,
        ),
      ));
      await settle(tester);

      expect(find.byType(EvalBar), findsOneWidget);
    });
  });

  group('switching the evaluation bar off', () {
    testWidgets('takes it off the board', (tester) async {
      // The kill switch that matters: shipping the bar in an app update
      // reaches players at different times, so for a while one side of a game
      // has it and the other does not. One flag turns it off for everyone.
      final ConfigClient config =
          await configWith(flags: {Feature.evalBar: false});
      await tester.pumpWidget(MaterialApp(home: HotSeatPage(config: config)));
      await settle(tester);

      expect(find.byType(EvalBar), findsNothing);
    });

    testWidgets('and the board is the same size either way', (tester) async {
      // A board that resizes when a flag flips is worse than either layout, so
      // GameStage reserves the bar's lane whether or not a bar is in it.
      final off = await configWith(flags: {Feature.evalBar: false});

      await tester.pumpWidget(const MaterialApp(home: HotSeatPage()));
      await settle(tester);
      final withBar = tester.getSize(find.byType(ChessBoard));

      await tester.pumpWidget(MaterialApp(home: HotSeatPage(config: off)));
      await settle(tester);
      final without = tester.getSize(find.byType(ChessBoard));

      expect(without.width, closeTo(withBar.width, 0.5));
    });

    testWidgets('the player can still turn it off for themselves',
        (tester) async {
      // Two switches, and they mean different things: the flag is ours, the
      // setting is theirs.
      await Settings.instance.setEvalBar(false);
      addTearDown(() => Settings.instance.setEvalBar(true));

      await tester.pumpWidget(const MaterialApp(home: HotSeatPage()));
      await settle(tester);

      expect(find.byType(EvalBar), findsNothing);
    });
  });
}
