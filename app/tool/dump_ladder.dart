import 'dart:convert';
import 'package:chessmate/features/engine/difficulty.dart';
void main() {
  // ignore: avoid_print
  print(jsonEncode(DifficultyLadder.defaults().toJson()));
}
