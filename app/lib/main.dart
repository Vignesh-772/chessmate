import 'package:flutter/material.dart';

import 'core/settings.dart';
import 'features/puzzles/puzzle.dart';
import 'core/theme.dart';
import 'features/home/home_page.dart';

Future<void> main() async {
  WidgetsFlutterBinding.ensureInitialized();
  // Read preferences before the first frame so the board never flashes the
  // default palette on the way to the chosen one.
  await Settings.instance.load();
  await PuzzleStore.instance.loadSaved();
  runApp(const ChessMateApp());
}

class ChessMateApp extends StatelessWidget {
  const ChessMateApp({super.key});

  @override
  Widget build(BuildContext context) {
    return ListenableBuilder(
      listenable: Settings.instance,
      builder: (context, _) => MaterialApp(
        title: 'ChessMate',
        debugShowCheckedModeBanner: false,
        theme: chessmateTheme(Brightness.light),
        darkTheme: chessmateTheme(Brightness.dark),
        home: const HomePage(),
      ),
    );
  }
}
