import 'package:flutter/material.dart';

import 'core/theme.dart';
import 'features/play_offline/hot_seat_page.dart';

void main() => runApp(const ChessMateApp());

class ChessMateApp extends StatelessWidget {
  const ChessMateApp({super.key});

  @override
  Widget build(BuildContext context) {
    return MaterialApp(
      title: 'ChessMate',
      debugShowCheckedModeBanner: false,
      theme: chessmateTheme(Brightness.light),
      darkTheme: chessmateTheme(Brightness.dark),
      home: const HotSeatPage(),
    );
  }
}
